//! **The boot sector and its parameter block** (`BPB` in the specification), parsed from hostile
//! bytes, and the FAT type the volume's cluster count makes it.
//!
//! Every field a later read depends on is checked here, once, so that what [`BootSector::parse`]
//! accepts describes a volume whose regions lie in order inside its own sector count and whose
//! table has an entry for every cluster. The offsets and the type rule are those of Microsoft's
//! "FAT: General Overview of On-Disk Format", version 1.03.

use crate::sector::{SectorDevice, SectorSize};

/// The cluster count below which a volume is FAT12, by the specification's rule.
const FAT16_MINIMUM_CLUSTERS: u32 = 4085;

/// The cluster count below which a volume is FAT16, and at or above which it is FAT32.
const FAT32_MINIMUM_CLUSTERS: u32 = 65_525;

/// The most clusters a FAT32 volume may hold: its highest cluster number, `clusters + 1`, must stay
/// below the bad-cluster marker `0x0FFF_FFF7` with the specification's margin.
const FAT32_MAXIMUM_CLUSTERS: u32 = 0x0FFF_FFF5 - 1;

/// The bytes of a sector the parse reads: the `BPB` at the start and the signature at 510.
const PARSED: usize = 512;

/// **The FAT type** (file allocation table type, "FAT: General Overview of On-Disk Format" version
/// 1.03, section 3, Boot Sector and `BPB`), decided by the count of data clusters. The variants
/// keep the specification's spelling, `Fat12`, `Fat16` and `Fat32`, each named for the width of
/// one table entry in bits.
///
/// The type string at `BS_FilSysType` is informational and never read. A volume whose `BPB` layout
/// disagrees with its cluster count is refused (see [`ParseError::LayoutContradictsClusterCount`]),
/// unless [`OpenOptions::with_small_fat32`] reads a FAT32 layout under 65525 clusters as FAT32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileAllocationTableType {
    /// **FAT12**, the 12-bit file allocation table: fewer than 4085 clusters; 12-bit table entries.
    #[doc(alias = "12-bit file allocation table")]
    Fat12,
    /// **FAT16**, the 16-bit file allocation table: from 4085 up to 65524 clusters; 16-bit table
    /// entries.
    #[doc(alias = "16-bit file allocation table")]
    Fat16,
    /// **FAT32**, the 32-bit file allocation table: 65525 clusters or more; 32-bit table entries
    /// whose top four bits are reserved.
    #[doc(alias = "32-bit file allocation table")]
    Fat32,
}

impl FileAllocationTableType {
    /// The type the specification assigns to a volume of `clusters` data clusters.
    pub const fn from_clusters(clusters: u32) -> FileAllocationTableType {
        if clusters < FAT16_MINIMUM_CLUSTERS {
            FileAllocationTableType::Fat12
        } else if clusters < FAT32_MINIMUM_CLUSTERS {
            FileAllocationTableType::Fat16
        } else {
            FileAllocationTableType::Fat32
        }
    }

    /// The width of one table entry in bits: 12, 16 or 32.
    pub const fn entry_bits(self) -> u32 {
        match self {
            FileAllocationTableType::Fat12 => 12,
            FileAllocationTableType::Fat16 => 16,
            FileAllocationTableType::Fat32 => 32,
        }
    }
}

/// **Where the root directory lives**, which is the one structural difference FAT32 makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootDirectory {
    /// FAT12 and FAT16: a fixed region between the last table and the first cluster.
    Region {
        /// The volume-relative sector the region begins at.
        first_sector: u64,
        /// How many sectors it spans.
        sectors: u64,
        /// How many 32-byte entries it holds.
        entries: u16,
    },
    /// FAT32: an ordinary cluster chain starting at this cluster.
    Cluster(crate::Cluster),
}

/// **Why a sector is not a boot sector this crate will read.** Each names the field it failed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ParseError {
    /// The buffer holds fewer than 512 bytes.
    TooShort,
    /// Bytes 510 and 511 are not `0x55 0xAA`.
    NoSignature,
    /// `BS_jmpBoot` is neither `0xEB ?? 0x90` nor `0xE9 ?? ??`.
    NoJump,
    /// `BPB_BytsPerSec` is not 512, 1024, 2048 or 4096.
    SectorSize,
    /// `BPB_SecPerClus` is not a power of two from 1 to 128.
    ClusterSize,
    /// `BPB_RsvdSecCnt` is zero, which would put the table over the boot sector.
    NoReservedSectors,
    /// `BPB_NumFATs` is zero.
    NoTables,
    /// `BPB_Media` is not `0xF0` or `0xF8` to `0xFF`.
    Media,
    /// Both `BPB_TotSec16` and `BPB_TotSec32` are zero.
    NoSectors,
    /// Both `BPB_FATSz16` and `BPB_FATSz32` are zero.
    NoTableSectors,
    /// The reserved sectors, the tables and the root directory region end past the volume's last
    /// sector.
    MetadataPastEnd,
    /// The data region holds no whole cluster.
    NoClusters,
    /// The `BPB` is laid out for one FAT type and the cluster count makes the volume another: a
    /// FAT32 layout (`BPB_FATSz16` and `BPB_RootEntCnt` zero) under 65525 clusters, or a FAT12 or
    /// FAT16 layout at or over it. Drivers disagree about such a volume, so the strict reading
    /// refuses it; [`OpenOptions::with_small_fat32`] reads the first kind as Linux does.
    LayoutContradictsClusterCount,
    /// More clusters than FAT32 can number.
    TooManyClusters,
    /// One table is too short to hold an entry for every cluster.
    TableTooSmall,
    /// FAT32's `BPB_RootClus` is not a data cluster of this volume.
    RootCluster,
    /// FAT32's `BPB_FSVer` is not 0.0, the only version the specification defines.
    Version,
    /// FAT32's `BPB_ExtFlags` names an active table the volume does not have.
    ActiveTable,
}

/// **Why [`BootSector::read`] failed**: the device's error, or the sector it returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReadError<E> {
    /// The device refused the read; its own error, unchanged.
    Device(E),
    /// Sector 0 is not a boot sector this crate will read.
    Refused(ParseError),
    /// The volume's `BPB_BytsPerSec` differs from the device's sector size.
    SectorSizeMismatch {
        /// What the device reports.
        device: SectorSize,
        /// What the volume's `BPB` states.
        volume: SectorSize,
    },
    /// The device's sectors are larger than the buffer the volume was opened with (see
    /// [`crate::Volume::open_with_buffer`]), so no sector would fit in it. Nothing was read.
    SectorLargerThanBuffer {
        /// What the device reports.
        device: SectorSize,
        /// The buffer's length in bytes.
        buffer_size_bytes: usize,
    },
}

/// **A parsed boot sector**: the volume's geometry, checked to be self-consistent.
///
/// Every value here comes from [`BootSector::parse`], which refuses a sector whose regions overlap,
/// run past the volume's last sector, or leave a cluster without a table entry. A caller can index
/// with these numbers without rechecking them against each other. They are not checked against the
/// device's length, which the crate does not know.
///
/// # Examples
///
/// ```
/// use file_allocation_table::efi_system_partition::{MINIMUM_FAT32_CLUSTERS, BYTES_PER_SECTOR};
/// use file_allocation_table::{
///     BootSector, FileAllocationTableType, NoClock, VolumeLayout, VolumeLayoutOptions,
/// };
///
/// let options = VolumeLayoutOptions::new(1024 * 1024)
///     .with_volume_id(1)
///     .with_label("EFI SYSTEM")
///     .and_then(|options| options.with_file("BOOTX64.EFI", 4096))?;
/// let volume = VolumeLayout::new(options, &mut NoClock)?;
/// let mut sector = [0u8; BYTES_PER_SECTOR];
/// volume.fill_sector(0, &mut sector)?;
///
/// let boot = BootSector::parse(&sector)?;
/// assert_eq!(boot.file_allocation_table_type(), FileAllocationTableType::Fat32);
/// assert!(boot.clusters() >= MINIMUM_FAT32_CLUSTERS);
/// # Ok::<(), Box<dyn core::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BootSector {
    bytes_per_sector: SectorSize,
    cluster_shift: u32,
    reserved_sectors: u64,
    tables: u8,
    table_sectors: u64,
    total_sectors: u64,
    media: u8,
    hidden_sectors: u64,
    file_allocation_table_type: FileAllocationTableType,
    clusters: u32,
    first_data_sector: u64,
    root: RootDirectory,
    active_table: Option<u8>,
    file_system_information_sector: Option<u64>,
    backup_boot_sector: Option<u64>,
    volume_id: Option<u32>,
}

/// A little-endian `u16` at `at`. The callers pass constant offsets under [`PARSED`].
fn get16(sector: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([sector[at], sector[at + 1]])
}

/// A little-endian `u32` at `at`. The callers pass constant offsets under [`PARSED`].
fn get32(sector: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([sector[at], sector[at + 1], sector[at + 2], sector[at + 3]])
}

/// Whether the `BPB`'s layout agrees with the type the cluster count gives: FAT32 has no 16-bit
/// table size and no fixed root region, and FAT12 and FAT16 have both.
fn layout_agrees(kind: FileAllocationTableType, table_sectors_16: u16, root_entries: u16) -> bool {
    match kind {
        FileAllocationTableType::Fat32 => table_sectors_16 == 0 && root_entries == 0,
        FileAllocationTableType::Fat12 | FileAllocationTableType::Fat16 => {
            table_sectors_16 != 0 && root_entries != 0
        }
    }
}

/// The FAT type of a volume of `clusters` with this `BPB` layout, or the refusal of a layout that
/// contradicts the count. With [`OpenOptions::with_small_fat32`], a FAT32 layout under the FAT32
/// floor reads as FAT32, as the Linux driver reads it.
fn layout_type(
    clusters: u32,
    table_sectors_16: u16,
    root_entries: u16,
    options: OpenOptions,
) -> Result<FileAllocationTableType, ParseError> {
    let counted = FileAllocationTableType::from_clusters(clusters);
    let fat32_layout = layout_agrees(
        FileAllocationTableType::Fat32,
        table_sectors_16,
        root_entries,
    );
    if options.small_fat32 && fat32_layout {
        return Ok(FileAllocationTableType::Fat32);
    }
    if !layout_agrees(counted, table_sectors_16, root_entries) {
        return Err(ParseError::LayoutContradictsClusterCount);
    }
    Ok(counted)
}

/// **How [`Volume::open_with`](crate::Volume::open_with) and [`BootSector::parse_with`] read a boot
/// sector.** [`OpenOptions::new`] is the strict reading [`BootSector::parse`] applies.
///
/// # Examples
///
/// ```
/// use file_allocation_table::OpenOptions;
///
/// let options = OpenOptions::new().with_small_fat32(true);
/// assert_ne!(options, OpenOptions::new());
/// assert_eq!(OpenOptions::default(), OpenOptions::new());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct OpenOptions {
    small_fat32: bool,
}

impl OpenOptions {
    /// **The strict reading**: a `BPB` layout that contradicts its cluster count is refused.
    pub const fn new() -> OpenOptions {
        OpenOptions { small_fat32: false }
    }

    /// **Whether a FAT32 layout under 65525 clusters reads as FAT32.**
    ///
    /// `mkfs.fat -F 32` makes such a volume with a warning. The specification types it FAT16 by
    /// its cluster count, and Linux reads it as FAT32 by its layout, so the strict reading refuses
    /// it ([`ParseError::LayoutContradictsClusterCount`]). With `true`, it reads as Linux reads it:
    /// FAT32, with 32-bit table entries and a root directory in a cluster chain. A FAT12 or FAT16
    /// layout at 65525 clusters or more is refused either way.
    pub const fn with_small_fat32(self, small_fat32: bool) -> OpenOptions {
        OpenOptions { small_fat32 }
    }
}

/// A reserved-region sector number from FAT32's `BPB`, or `None` when it names no sector the
/// reserved region holds: 0 and `0xFFFF` mean "none", and a number at or past the region is
/// ignored rather than followed.
fn reserved_pointer(value: u16, reserved_sectors: u64) -> Option<u64> {
    (value != 0 && u64::from(value) < reserved_sectors).then_some(u64::from(value))
}

impl BootSector {
    /// **Parse a boot sector from `sector`**, which holds at least its first 512 bytes.
    ///
    /// Returns the volume's geometry, or the first field that makes it unreadable. Never panics
    /// and never reads past byte 511, whatever `sector` holds.
    ///
    /// # Errors
    ///
    /// The [`ParseError`](crate::ParseError) variant that names the first field the sector fails
    /// on, from [`ParseError::TooShort`](crate::ParseError::TooShort) for a buffer under 512 bytes
    /// to [`ParseError::ActiveTable`](crate::ParseError::ActiveTable); each variant names its
    /// field.
    pub fn parse(sector: &[u8]) -> Result<BootSector, ParseError> {
        BootSector::parse_with(sector, OpenOptions::new())
    }

    /// **Parse a boot sector from `sector` as `options` say**; [`BootSector::parse`] with
    /// [`OpenOptions::new`] is the strict reading.
    ///
    /// # Errors
    ///
    /// As [`BootSector::parse`]; with [`OpenOptions::with_small_fat32`] a small FAT32 layout is
    /// read rather than refused with
    /// [`ParseError::LayoutContradictsClusterCount`].
    pub fn parse_with(sector: &[u8], options: OpenOptions) -> Result<BootSector, ParseError> {
        let sector = sector.get(..PARSED).ok_or(ParseError::TooShort)?;
        if sector[510] != 0x55 || sector[511] != 0xAA {
            return Err(ParseError::NoSignature);
        }
        if !((sector[0] == 0xEB && sector[2] == 0x90) || sector[0] == 0xE9) {
            return Err(ParseError::NoJump);
        }
        let sector_size =
            SectorSize::from_bytes(get16(sector, 11)).ok_or(ParseError::SectorSize)?;
        let per_cluster = sector[13];
        if !per_cluster.is_power_of_two() {
            return Err(ParseError::ClusterSize);
        }
        let cluster_shift = per_cluster.trailing_zeros();
        let reserved_sectors = u64::from(get16(sector, 14));
        if reserved_sectors == 0 {
            return Err(ParseError::NoReservedSectors);
        }
        let tables = sector[16];
        if tables == 0 {
            return Err(ParseError::NoTables);
        }
        let media = sector[21];
        if media != 0xF0 && media < 0xF8 {
            return Err(ParseError::Media);
        }
        let root_entries = get16(sector, 17);
        let total_sectors = match get16(sector, 19) {
            0 => u64::from(get32(sector, 32)),
            small => u64::from(small),
        };
        if total_sectors == 0 {
            return Err(ParseError::NoSectors);
        }
        let table_sectors_16 = get16(sector, 22);
        let table_sectors = match table_sectors_16 {
            0 => u64::from(get32(sector, 36)),
            small => u64::from(small),
        };
        if table_sectors == 0 {
            return Err(ParseError::NoTableSectors);
        }

        // Every sum and product below is taken in u64, where none of them can overflow: the
        // largest is 65535 + 255 * (2^32 - 1) + 2^16 sectors.
        let root_sectors = (u64::from(root_entries) * 32 + sector_size.size_bytes() as u64 - 1)
            >> sector_size.shift();
        let root_first = reserved_sectors + u64::from(tables) * table_sectors;
        let first_data_sector = root_first + root_sectors;
        let data_sectors = total_sectors
            .checked_sub(first_data_sector)
            .ok_or(ParseError::MetadataPastEnd)?;
        // Bounded by `total_sectors`, which is at most 2^32 - 1, so the cluster count fits a u32.
        let clusters = (data_sectors >> cluster_shift) as u32;
        if clusters == 0 {
            return Err(ParseError::NoClusters);
        }

        let file_allocation_table_type =
            layout_type(clusters, table_sectors_16, root_entries, options)?;
        if clusters > FAT32_MAXIMUM_CLUSTERS {
            return Err(ParseError::TooManyClusters);
        }
        // Clusters 0 and 1 have table entries too, which is why the table needs `clusters + 2`.
        let needed_bits =
            (u64::from(clusters) + 2) * u64::from(file_allocation_table_type.entry_bits());
        let held_bits = table_sectors << (sector_size.shift() + 3);
        if needed_bits > held_bits {
            return Err(ParseError::TableTooSmall);
        }

        let mut boot = BootSector {
            bytes_per_sector: sector_size,
            cluster_shift,
            reserved_sectors,
            tables,
            table_sectors,
            total_sectors,
            media,
            hidden_sectors: u64::from(get32(sector, 28)),
            file_allocation_table_type,
            clusters,
            first_data_sector,
            root: RootDirectory::Region {
                first_sector: root_first,
                sectors: root_sectors,
                entries: root_entries,
            },
            active_table: None,
            file_system_information_sector: None,
            backup_boot_sector: None,
            volume_id: (sector[38] == 0x29).then(|| get32(sector, 39)),
        };
        if file_allocation_table_type == FileAllocationTableType::Fat32 {
            boot.parse_fat32(sector)?;
        }
        Ok(boot)
    }

    /// The fields only FAT32's extended `BPB` carries, at offsets 36 to 89.
    fn parse_fat32(&mut self, sector: &[u8]) -> Result<(), ParseError> {
        if get16(sector, 42) != 0 {
            return Err(ParseError::Version);
        }
        let root = get32(sector, 44);
        if self.first_sector_of(root).is_none() {
            return Err(ParseError::RootCluster);
        }
        self.root = RootDirectory::Cluster(crate::Cluster::new(root));
        // Bit 7 clear means every table is a mirror and a writer updates them all; set, bits 0 to
        // 3 name the one table that is live.
        let flags = get16(sector, 40);
        if flags & 0x80 != 0 {
            let active = (flags & 0x0F) as u8;
            if active >= self.tables {
                return Err(ParseError::ActiveTable);
            }
            self.active_table = Some(active);
        }
        self.file_system_information_sector =
            reserved_pointer(get16(sector, 48), self.reserved_sectors);
        self.backup_boot_sector = reserved_pointer(get16(sector, 50), self.reserved_sectors);
        self.volume_id = (sector[66] == 0x29).then(|| get32(sector, 67));
        Ok(())
    }

    /// **Read and parse sector 0 of `device`.**
    ///
    /// Refuses a volume whose `BPB_BytsPerSec` is not the device's sector size, since every later
    /// read would land at the wrong offset.
    ///
    /// # Errors
    ///
    /// [`ReadError::Device`](crate::ReadError::Device) when the device refuses the read,
    /// [`ReadError::Refused`](crate::ReadError::Refused) with the [`ParseError`](crate::ParseError)
    /// when sector 0 is not a boot sector this crate reads, and
    /// [`ReadError::SectorSizeMismatch`](crate::ReadError::SectorSizeMismatch) when the volume's
    /// sector size is not the device's.
    pub fn read<D: SectorDevice>(device: &mut D) -> Result<BootSector, ReadError<D::Error>> {
        BootSector::read_with(device, OpenOptions::new())
    }

    /// Read and parse sector 0 of `device` as `options` say.
    pub(crate) fn read_with<D: SectorDevice>(
        device: &mut D,
        options: OpenOptions,
    ) -> Result<BootSector, ReadError<D::Error>> {
        let size = device.sector_size();
        let mut buffer = [0u8; SectorSize::MAXIMUM_BYTES];
        let buffer = &mut buffer[..size.size_bytes()];
        device.read_sector(0, buffer).map_err(ReadError::Device)?;
        let boot = BootSector::parse_with(buffer, options).map_err(ReadError::Refused)?;
        if boot.bytes_per_sector != size {
            return Err(ReadError::SectorSizeMismatch {
                device: size,
                volume: boot.bytes_per_sector,
            });
        }
        Ok(boot)
    }

    /// The volume's sector size, from `BPB_BytsPerSec`.
    pub const fn sector_size(&self) -> SectorSize {
        self.bytes_per_sector
    }

    /// Sectors per cluster: a power of two from 1 to 128.
    pub const fn sectors_per_cluster(&self) -> u32 {
        1 << self.cluster_shift
    }

    /// Bytes per cluster: from 512 to 512 KiB.
    pub const fn bytes_per_cluster(&self) -> u32 {
        (self.bytes_per_sector.size_bytes() as u32) << self.cluster_shift
    }

    /// The FAT type, from the cluster count.
    pub const fn file_allocation_table_type(&self) -> FileAllocationTableType {
        self.file_allocation_table_type
    }

    /// How many data clusters the volume has. They are numbered 2 to `clusters() + 1`.
    pub const fn clusters(&self) -> u32 {
        self.clusters
    }

    /// The volume's sector count, from `BPB_TotSec16` or `BPB_TotSec32`.
    pub const fn total_sectors(&self) -> u64 {
        self.total_sectors
    }

    /// Sectors ahead of the first table, the boot sector among them.
    pub const fn reserved_sectors(&self) -> u64 {
        self.reserved_sectors
    }

    /// How many copies of the table the volume holds.
    pub const fn table_count(&self) -> u8 {
        self.tables
    }

    /// Sectors in one copy of the table.
    pub const fn table_sectors(&self) -> u64 {
        self.table_sectors
    }

    /// The volume-relative sector table `index` begins at, or `None` when the volume has no such
    /// table.
    pub const fn table_first_sector(&self, index: u8) -> Option<u64> {
        if index >= self.tables {
            return None;
        }
        Some(self.table_start(index))
    }

    /// The volume-relative sector table `index` begins at, for an `index` the caller took from the
    /// live copies, which are always below the table count.
    pub(crate) const fn table_start(&self, index: u8) -> u64 {
        self.reserved_sectors + index as u64 * self.table_sectors
    }

    /// The one table a FAT32 volume keeps live, when `BPB_ExtFlags` turns mirroring off; `None`
    /// when every table is a mirror, which FAT12 and FAT16 always are.
    pub const fn active_table(&self) -> Option<u8> {
        self.active_table
    }

    /// The volume-relative sector cluster 2 begins at.
    pub const fn first_data_sector(&self) -> u64 {
        self.first_data_sector
    }

    /// Where the root directory lives.
    pub const fn root_directory(&self) -> RootDirectory {
        self.root
    }

    /// The media descriptor byte, `BPB_Media`.
    pub const fn media(&self) -> u8 {
        self.media
    }

    /// `BPB_HiddSec`: the sectors ahead of the volume on its disk, as the formatter recorded them.
    /// Informational; nothing in this crate reads through it.
    pub const fn hidden_sectors(&self) -> u64 {
        self.hidden_sectors
    }

    /// **FAT32 file system information sector** ("FAT: General Overview of On-Disk Format" version
    /// 1.03, section 5, "FAT32 `FSInfo` Sector Structure and Backup Boot Sector"): the sector
    /// holding the free-cluster hints, or `None` when the `BPB` names none inside the reserved
    /// region.
    #[doc(alias = "file system information sector")]
    #[doc(alias = "FSInfo")]
    pub const fn file_system_information_sector(&self) -> Option<u64> {
        self.file_system_information_sector
    }

    /// FAT32's backup boot sector, or `None` when the `BPB` names none inside the reserved region.
    pub const fn backup_boot_sector(&self) -> Option<u64> {
        self.backup_boot_sector
    }

    /// The volume serial number, when the extended boot signature `0x29` says it is present.
    pub const fn volume_id(&self) -> Option<u32> {
        self.volume_id
    }

    /// **The volume-relative sector `cluster` begins at**, or `None` when `cluster` is not one of
    /// this volume's data clusters (2 to `clusters() + 1`). The cluster's
    /// [`BootSector::sectors_per_cluster`] sectors all lie inside the volume.
    pub const fn cluster_first_sector(&self, cluster: crate::Cluster) -> Option<u64> {
        self.first_sector_of(cluster.get())
    }

    /// [`BootSector::cluster_first_sector`] for a cluster number the crate holds as it was read.
    pub(crate) const fn first_sector_of(&self, cluster: u32) -> Option<u64> {
        if cluster < 2 || cluster - 2 >= self.clusters {
            return None;
        }
        Some(self.first_data_sector + (((cluster - 2) as u64) << self.cluster_shift))
    }
}

#[cfg(kani)]
mod verification;

#[cfg(test)]
pub(crate) mod tests;
