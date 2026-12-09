//! **Allocation**: finding a free cluster, linking it into a chain, and giving a chain back, over
//! a table the crate writes through every copy.
//!
//! The chain operations are written against [`LinksMut`], the table's two verbs, so the proofs in
//! `verification.rs` run them over a model table whose size Kani can unroll; [`Volume`] is the
//! one implementation that touches a device. Every operation moves a chain between two states the
//! specification allows, in an order a crash leaves at worst a leaked cluster and never a cluster
//! two chains share:
//!
//! - A cluster is marked end-of-chain before anything links to it.
//! - A chain is cut by marking its new last cluster end-of-chain first, then freeing the tail.
//! - A chain is freed from its first cluster on, one entry at a time.
//!
//! The FAT32 file system information hints are kept in memory as the operations change them and
//! written by [`crate::WritableVolume::mark_clean`]. A volume that is dropped without `mark_clean`
//! leaves hints the specification already calls untrustworthy.

use crate::boot_sector::FileAllocationTableType;
use crate::file_system_information::FileSystemInformation;
use crate::reader::{ChainError, Cluster, Links, Volume, Walk, is_data};
use crate::sector::WritableSectorDevice;
use crate::table::{self, TableEntry};

/// **Why an allocation or a release stopped.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AllocationError<E> {
    /// The table or a sector could not be read or written; the chain error, unchanged.
    Chain(ChainError<E>),
    /// Every data cluster is in use.
    VolumeFull,
    /// The cluster to extend is not the last of its chain: its entry is not end-of-chain.
    NotTheEndOfAChain(u32),
}

impl<E> From<ChainError<E>> for AllocationError<E> {
    fn from(error: ChainError<E>) -> Self {
        AllocationError::Chain(error)
    }
}

/// **A table the chain operations can read and change**: [`Links`] plus the one write.
pub(crate) trait LinksMut: Links {
    /// Store `entry` as data cluster `cluster`'s entry, in every copy of the table the volume
    /// keeps live. Refuses a cluster that is not a data cluster.
    fn set_table_entry(
        &mut self,
        cluster: u32,
        entry: TableEntry,
    ) -> Result<(), ChainError<Self::Error>>;

    /// Take a free cluster for the end of a chain: linked after `last` when given, else the first
    /// of a new chain. `Ok(None)` means the volume has no free cluster.
    fn append(&mut self, last: Option<u32>) -> Result<Option<u32>, ChainError<Self::Error>>;
}

/// **Find a free cluster, mark it end-of-chain and return it.** The search starts at `hint`
/// (cluster 2 when `hint` is not a data cluster), wraps once and reads each data cluster's entry
/// at most once. `Ok(None)` means no cluster is free.
pub(crate) fn allocate<L: LinksMut>(
    links: &mut L,
    hint: u32,
) -> Result<Option<u32>, ChainError<L::Error>> {
    let Some(cluster) = find_free(links, hint)? else {
        return Ok(None);
    };
    links.set_table_entry(cluster, TableEntry::EndOfChain)?;
    Ok(Some(cluster))
}

/// **Find a free cluster and change nothing**: the search [`allocate`] makes, from `hint`, wrapping
/// once and reading each data cluster's entry at most once. `Ok(None)` means no cluster is free.
pub(crate) fn find_free<L: Links>(
    links: &mut L,
    hint: u32,
) -> Result<Option<u32>, ChainError<L::Error>> {
    let clusters = links.clusters();
    let start = if is_data(clusters, hint) { hint - 2 } else { 0 };
    for step in 0..clusters {
        // `start < clusters` and `step < clusters`, so the sum cannot reach 2 * clusters + 2.
        let cluster = 2 + (start + step) % clusters;
        if links.table_entry(cluster)? == TableEntry::Free {
            return Ok(Some(cluster));
        }
    }
    Ok(None)
}

/// **Free every cluster of the chain that starts at `first`**, in chain order, and return how many.
///
/// Ends at the end-of-chain entry. A broken entry, or a chain with more clusters than the volume
/// holds, ends it with the error after the clusters before it are free. A chain that loops reaches
/// a cluster it has already freed, whose entry reads free, so it ends there.
pub(crate) fn deallocate_chain<L: LinksMut>(
    links: &mut L,
    first: u32,
) -> Result<u32, ChainError<L::Error>> {
    let clusters = links.clusters();
    if !is_data(clusters, first) {
        return Err(ChainError::NotADataCluster(Cluster(first)));
    }
    let mut cluster = first;
    let mut freed = 0;
    loop {
        let entry = links.table_entry(cluster)?;
        let next = match entry {
            TableEntry::EndOfChain => None,
            TableEntry::Next(next) if is_data(clusters, next.0) => Some(next),
            entry => {
                return Err(ChainError::Broken {
                    cluster: Cluster(cluster),
                    entry,
                });
            }
        };
        links.set_table_entry(cluster, TableEntry::Free)?;
        freed += 1;
        let Some(next) = next else {
            return Ok(freed);
        };
        if freed >= clusters {
            return Err(ChainError::TooLong);
        }
        cluster = next.0;
    }
}

/// **Cut the chain that starts at `first` to its first `keep` clusters**, and return how many
/// clusters it freed. A chain of `keep` clusters or fewer is left alone. `keep` of 0 frees the
/// whole chain, and the caller must forget `first`.
pub(crate) fn truncate_chain<L: LinksMut>(
    links: &mut L,
    first: u32,
    keep: u32,
) -> Result<u32, ChainError<L::Error>> {
    if keep == 0 {
        return deallocate_chain(links, first);
    }
    let mut walk = Walk::new(first);
    let mut last = first;
    for _ in 0..keep {
        match walk.step(links) {
            Some(cluster) => last = cluster?,
            None => return Ok(0),
        }
    }
    match links.table_entry(last)? {
        TableEntry::EndOfChain => Ok(0),
        TableEntry::Next(tail) if is_data(links.clusters(), tail.0) => {
            // The cut goes in before the tail is freed: a crash between the two leaks the tail.
            links.set_table_entry(last, TableEntry::EndOfChain)?;
            deallocate_chain(links, tail.0)
        }
        entry => Err(ChainError::Broken {
            cluster: Cluster(last),
            entry,
        }),
    }
}

/// **What the writer remembers between calls**: where to start looking for a free cluster, the
/// free count if it is known, and whether the file system information sector is out of date.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WriterState {
    /// Where the next search for a free cluster starts.
    pub(crate) next_free: u32,
    /// The free-cluster count, when the file system information sector or an earlier scan gave one.
    pub(crate) free_clusters: Option<u32>,
    /// Whether the hints were read from the device yet.
    loaded: bool,
    /// Whether the hints differ from what the device holds.
    pub(crate) hints_changed: bool,
    /// Whether this volume cleared the clean-shutdown bit and has not set it back.
    marked_dirty: bool,
    /// Whether the clean-shutdown bit was set before this volume cleared it.
    was_clean: bool,
}

impl WriterState {
    pub(crate) const fn new() -> WriterState {
        WriterState {
            next_free: 2,
            free_clusters: None,
            loaded: false,
            hints_changed: false,
            marked_dirty: false,
            was_clean: false,
        }
    }
}

impl<D: WritableSectorDevice, const BUFFER_BYTES: usize> LinksMut for Volume<D, BUFFER_BYTES> {
    fn set_table_entry(
        &mut self,
        cluster: u32,
        entry: TableEntry,
    ) -> Result<(), ChainError<D::Error>> {
        self.write_table_entry(cluster, entry)
    }

    fn append(&mut self, last: Option<u32>) -> Result<Option<u32>, ChainError<D::Error>> {
        match self.allocate_cluster(last) {
            Ok(cluster) => Ok(Some(cluster)),
            Err(AllocationError::VolumeFull) => Ok(None),
            Err(AllocationError::Chain(error)) => Err(error),
            Err(AllocationError::NotTheEndOfAChain(cluster)) => Err(ChainError::Broken {
                cluster: Cluster(cluster),
                entry: TableEntry::Reserved,
            }),
        }
    }
}

impl<D: WritableSectorDevice, const BUFFER_BYTES: usize> Volume<D, BUFFER_BYTES> {
    /// Read volume-relative `sector` into the volume's own buffer, which the cache no longer
    /// describes.
    fn read_into_buffer(&mut self, sector: u64) -> Result<(), ChainError<D::Error>> {
        let size = self.boot.sector_size().size_bytes();
        self.cached = None;
        self.device
            .read_sector(sector, &mut self.buffer[..size])
            .map_err(ChainError::Device)
    }

    /// Write the volume's own buffer to volume-relative `sector`. Once the write succeeds the
    /// buffer is that sector's bytes, so the cache holds it.
    fn write_buffer(&mut self, sector: u64) -> Result<(), ChainError<D::Error>> {
        let size = self.boot.sector_size().size_bytes();
        self.cached = None;
        self.device
            .write_sector(sector, &self.buffer[..size])
            .map_err(ChainError::Device)?;
        self.cached = Some(sector);
        Ok(())
    }

    /// Store `entry` for `cluster` in every live copy of the table, read-modify-write one sector
    /// at a time. A FAT12 entry that straddles two sectors rewrites both, the later one first.
    pub(crate) fn write_table_entry(
        &mut self,
        cluster: u32,
        entry: TableEntry,
    ) -> Result<(), ChainError<D::Error>> {
        self.boot
            .first_sector_of(cluster)
            .ok_or(ChainError::NotADataCluster(Cluster(cluster)))?;
        let raw = entry.encode(self.boot.file_allocation_table_type());
        self.write_raw_entry(cluster, raw)
    }

    /// Store `raw` as table entry `cluster` (any index below `clusters() + 2`) in every live copy.
    fn write_raw_entry(&mut self, cluster: u32, raw: u32) -> Result<(), ChainError<D::Error>> {
        self.slot_cursor = None;
        let boot = self.boot;
        let file_allocation_table_type = boot.file_allocation_table_type();
        let wanted = table::entry_size_bytes(file_allocation_table_type);
        let size = boot.sector_size().size_bytes();
        for copy in self.live_tables() {
            let (sector, within) = table::raw_position_in(&boot, cluster, copy)
                .ok_or(ChainError::NotADataCluster(Cluster(cluster)))?;
            let here = wanted.min(size - within);
            let mut bytes = [0u8; 4];
            self.load(sector)?;
            bytes[..here].copy_from_slice(&self.buffer[within..within + here]);
            if here < wanted {
                self.load(sector + 1)?;
                bytes[here..wanted].copy_from_slice(&self.buffer[..wanted - here]);
            }
            table::store(file_allocation_table_type, cluster, &mut bytes, raw);
            if here < wanted {
                self.cached = None;
                self.buffer[..wanted - here].copy_from_slice(&bytes[here..wanted]);
                self.write_buffer(sector + 1)?;
                self.load(sector)?;
            }
            self.cached = None;
            self.buffer[within..within + here].copy_from_slice(&bytes[..here]);
            self.write_buffer(sector)?;
        }
        Ok(())
    }

    /// The copies of the table a write keeps live: the active one when mirroring is off, else all.
    fn live_tables(&self) -> core::ops::Range<u8> {
        match self.boot.active_table() {
            Some(only) => only..only + 1,
            None => 0..self.boot.table_count(),
        }
    }

    /// **Mark `new` end-of-chain and link `last` to it**, in every live copy. When both entries lie
    /// whole in one sector of every copy, each copy takes one read-modify-write that carries both,
    /// so no state on the medium links to `new` before it is marked. Otherwise `new` is marked in
    /// every copy before `last` links to it in any.
    fn write_link(&mut self, last: u32, new: u32) -> Result<(), ChainError<D::Error>> {
        self.slot_cursor = None;
        let boot = self.boot;
        let file_allocation_table_type = boot.file_allocation_table_type();
        let wanted = table::entry_size_bytes(file_allocation_table_type);
        let size = boot.sector_size().size_bytes();
        // Every copy has one layout, so one placement of each entry answers for all copies.
        let (sector_new, within_new) = table::offset_in_table(&boot, new);
        let (sector_last, within_last) = table::offset_in_table(&boot, last);
        let whole = |within: usize| within + wanted <= size;
        if sector_new != sector_last || !whole(within_new) || !whole(within_last) {
            self.write_table_entry(new, TableEntry::EndOfChain)?;
            return self.write_table_entry(last, TableEntry::Next(Cluster(new)));
        }
        let end = TableEntry::EndOfChain.encode(file_allocation_table_type);
        let link = TableEntry::Next(Cluster(new)).encode(file_allocation_table_type);
        for copy in self.live_tables() {
            let sector = boot.table_start(copy) + sector_new;
            self.load(sector)?;
            self.cached = None;
            for (cluster, within, raw) in [(new, within_new, end), (last, within_last, link)] {
                let mut bytes = [0u8; 4];
                bytes[..wanted].copy_from_slice(&self.buffer[within..within + wanted]);
                table::store(file_allocation_table_type, cluster, &mut bytes, raw);
                self.buffer[within..within + wanted].copy_from_slice(&bytes[..wanted]);
            }
            self.write_buffer(sector)?;
        }
        Ok(())
    }

    /// Clear the clean-shutdown bit before the first change after open or after `mark_clean`, and
    /// remember whether it was set. A volume found dirty stays dirty at the next `mark_clean`,
    /// since this crate cannot know the earlier writer left it consistent.
    pub(crate) fn begin_change(&mut self) -> Result<(), ChainError<D::Error>> {
        if self.writer.marked_dirty {
            return Ok(());
        }
        if let Some(bit) = self.clean_bit() {
            let entry = self.read_raw_entry(1)?;
            self.writer.was_clean = entry & bit != 0;
            if self.writer.was_clean {
                self.write_raw_entry(1, entry & !bit)?;
            }
        }
        self.writer.marked_dirty = true;
        Ok(())
    }

    /// Read the file system information hints from the device the first time a change needs them.
    fn load_hints(&mut self) -> Result<(), ChainError<D::Error>> {
        if self.writer.loaded {
            return Ok(());
        }
        self.writer.loaded = true;
        if let Some(sector) = self.boot.file_system_information_sector() {
            self.read_into_buffer(sector)?;
            let size = self.boot.sector_size().size_bytes();
            if let Ok(info) =
                FileSystemInformation::parse(&self.buffer[..size], self.boot.clusters())
            {
                self.writer.free_clusters = info.free_cluster_count();
                self.writer.next_free = info.next_free_cluster().map_or(2, Cluster::get);
            }
        }
        Ok(())
    }

    /// **Take one free cluster, mark it the end of a chain, and return it.** With `extending` set
    /// to the last cluster of a chain, the new cluster is linked after it, so the chain grows by
    /// one. The new cluster's bytes are whatever the device held; a caller that needs zeros writes
    /// them.
    ///
    /// The search starts at the cluster after the last one this volume handed out, or at
    /// the file system information sector's hint when the volume has not allocated yet. Refuses an
    /// `extending` cluster whose entry is not end-of-chain, and a full volume.
    pub(crate) fn allocate_cluster(
        &mut self,
        extending: Option<u32>,
    ) -> Result<u32, AllocationError<D::Error>> {
        self.begin_change()?;
        self.load_hints()?;
        if let Some(last) = extending {
            let entry = self.table_entry(Cluster(last))?;
            if entry != TableEntry::EndOfChain {
                return Err(AllocationError::NotTheEndOfAChain(last));
            }
        }
        let clusters = self.boot.clusters();
        let hint = self.writer.next_free;
        let cluster = match extending {
            None => allocate(self, hint)?.ok_or(AllocationError::VolumeFull)?,
            Some(last) => {
                let cluster = find_free(self, hint)?.ok_or(AllocationError::VolumeFull)?;
                if let Err(error) = self.write_link(last, cluster) {
                    // Give the cluster back, so a failed link does not leak it. If this write
                    // fails too, the cluster stays marked and the error that matters is the first.
                    let _ = self.write_table_entry(cluster, TableEntry::Free);
                    return Err(error.into());
                }
                cluster
            }
        };
        self.writer.next_free = if cluster - 2 + 1 < clusters {
            cluster + 1
        } else {
            2
        };
        self.writer.free_clusters = self.writer.free_clusters.map(|n| n.saturating_sub(1));
        self.writer.hints_changed = true;
        Ok(cluster)
    }

    /// **Free every cluster of the chain that starts at `first`**, and return how many.
    pub(crate) fn deallocate_chain(
        &mut self,
        first: u32,
    ) -> Result<u32, AllocationError<D::Error>> {
        self.begin_change()?;
        self.load_hints()?;
        let result = deallocate_chain(self, first);
        self.note_released(&result);
        Ok(result?)
    }

    /// **Cut the chain that starts at `first` to its first `keep` clusters**, and return how many
    /// clusters it freed. A `keep` of 0 frees the whole chain.
    pub(crate) fn truncate_chain(
        &mut self,
        first: u32,
        keep: u32,
    ) -> Result<u32, AllocationError<D::Error>> {
        self.begin_change()?;
        self.load_hints()?;
        let result = truncate_chain(self, first, keep);
        self.note_released(&result);
        Ok(result?)
    }

    /// Account for clusters a release freed, including the ones freed before it failed.
    fn note_released(&mut self, result: &Result<u32, ChainError<D::Error>>) {
        if let Ok(freed) = result {
            let clusters = self.boot.clusters();
            self.writer.free_clusters = self
                .writer
                .free_clusters
                .map(|n| n.saturating_add(*freed).min(clusters));
            self.writer.hints_changed |= *freed > 0;
        } else {
            // A failed release freed an unknown number: the count is no longer known.
            self.writer.free_clusters = None;
            self.writer.hints_changed = true;
        }
    }

    /// **Mark the volume clean**: set the clean-shutdown bit again if this volume was clean when
    /// it was opened, and write the file system information hints to the device when an operation
    /// changed them. FAT12 and FAT16 volumes have no file system information sector, and a FAT32
    /// volume whose file system information sector is missing, or whose three signatures are not
    /// all right, is left alone: the crate never makes a sector into a file system information
    /// sector.
    pub(crate) fn mark_clean(&mut self) -> Result<(), ChainError<D::Error>> {
        if self.writer.hints_changed {
            self.write_hints()?;
        }
        if self.writer.marked_dirty {
            if let (Some(bit), true) = (self.clean_bit(), self.writer.was_clean) {
                let entry = self.read_raw_entry(1)?;
                self.write_raw_entry(1, entry + bit)?;
            }
            self.writer.marked_dirty = false;
        }
        Ok(())
    }

    /// Write the file system information hints.
    fn write_hints(&mut self) -> Result<(), ChainError<D::Error>> {
        if let Some(sector) = self.boot.file_system_information_sector() {
            self.read_into_buffer(sector)?;
            let size = self.boot.sector_size().size_bytes();
            let free = self.writer.free_clusters;
            let next = self.writer.next_free;
            if FileSystemInformation::store(&mut self.buffer[..size], free, Some(next)) {
                self.write_buffer(sector)?;
            }
        }
        self.writer.hints_changed = false;
        Ok(())
    }
}

impl<D: crate::sector::SectorDevice, const BUFFER_BYTES: usize> Volume<D, BUFFER_BYTES> {
    /// The clean-shutdown bit of table entry 1, or `None` for FAT12, which has none.
    fn clean_bit(&self) -> Option<u32> {
        match self.boot.file_allocation_table_type() {
            FileAllocationTableType::Fat12 => None,
            FileAllocationTableType::Fat16 => Some(0x8000),
            FileAllocationTableType::Fat32 => Some(0x0800_0000),
        }
    }

    /// **Whether the volume was shut down cleanly**, from the bit in table entry 1: `Ok(None)` on
    /// FAT12, which keeps no such bit. A volume this crate is changing reads as not clean until
    /// [`crate::WritableVolume::mark_clean`] sets the bit again.
    ///
    /// # Errors
    ///
    /// [`ChainError::Device`](crate::ChainError::Device) when the device refuses a read.
    pub fn is_clean(&mut self) -> Result<Option<bool>, ChainError<D::Error>> {
        let Some(bit) = self.clean_bit() else {
            return Ok(None);
        };
        Ok(Some(self.read_raw_entry(1)? & bit != 0))
    }

    /// **Count the free clusters** by reading the whole table: exact where the file system
    /// information sector is a hint.
    ///
    /// # Errors
    ///
    /// [`ChainError::Device`](crate::ChainError::Device) when the device refuses a read.
    pub fn count_free_clusters(&mut self) -> Result<u32, ChainError<D::Error>> {
        let clusters = self.boot.clusters();
        let mut free = 0;
        for cluster in 2..clusters + 2 {
            if self.table_entry(Cluster(cluster))? == TableEntry::Free {
                free += 1;
            }
        }
        Ok(free)
    }

    /// **The file system information hints the device holds**, or `Ok(None)` for a volume with no
    /// file system information sector or one whose signatures are wrong.
    ///
    /// # Errors
    ///
    /// [`ChainError::Device`](crate::ChainError::Device) when the device refuses a read. A sector
    /// that is not a file system information sector is `Ok(None)`, not an error.
    pub fn file_system_information(
        &mut self,
    ) -> Result<Option<FileSystemInformation>, ChainError<D::Error>> {
        let Some(sector) = self.boot.file_system_information_sector() else {
            return Ok(None);
        };
        let size = self.boot.sector_size().size_bytes();
        let mut buffer = [0u8; BUFFER_BYTES];
        self.device
            .read_sector(sector, &mut buffer[..size])
            .map_err(ChainError::Device)?;
        self.cached = None;
        Ok(FileSystemInformation::parse(&buffer[..size], self.boot.clusters()).ok())
    }
}

#[cfg(kani)]
pub(crate) mod verification;

#[cfg(test)]
mod tests;
