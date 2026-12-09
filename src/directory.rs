//! **Directory entries**: each 32-byte slot of a directory parsed from hostile bytes, and a
//! directory read slot by slot through its region or its cluster chain.
//!
//! A slot is the end of the directory, a free slot, a short (8.3) entry, or one piece of a long
//! name. This module reports each long-name piece as it stands; `named_entry.rs` assembles the
//! pieces and checks their checksum against the short entry that follows. The layouts are those of
//! Microsoft's "FAT: General Overview of On-Disk Format", version 1.03, sections 6 and 7.

use crate::attributes::Attributes;
use crate::boot_sector::{BootSector, FileAllocationTableType, RootDirectory};
use crate::reader::{ChainError, Cluster, Links, Volume, Walk};
use crate::sector::{SectorDevice, SectorSize};
use crate::time::{CivilDateTime, Stamp};

/// The bytes of one directory slot.
pub const SLOT_BYTES: usize = 32;

/// `DIR_Attr`'s read-only bit.
const READ_ONLY: u8 = 0x01;
/// `DIR_Attr`'s hidden bit.
const HIDDEN: u8 = 0x02;
/// `DIR_Attr`'s system bit.
const SYSTEM: u8 = 0x04;
/// `DIR_Attr`'s volume-label bit.
const VOLUME_ID: u8 = 0x08;
/// `DIR_Attr`'s directory bit.
const DIRECTORY: u8 = 0x10;
/// The low four attribute bits together, which mark a long-name slot.
const LONG_NAME: u8 = READ_ONLY | HIDDEN | SYSTEM | VOLUME_ID;
/// The attribute bits a long-name test looks at: the six the specification defines.
const LONG_NAME_MASK: u8 = 0x3F;
/// The first name byte of a free slot.
const FREE: u8 = 0xE5;
/// `DIR_NTRes` bit 3: the base of the short name reads in lower case. Windows and Linux write it
/// for a lower-case name that fits 8.3, with no long name.
const LOWER_CASE_BASE: u8 = 0x08;
/// `DIR_NTRes` bit 4: the extension of the short name reads in lower case.
const LOWER_CASE_EXTENSION: u8 = 0x10;
/// The ordinal bit that marks a long name's last piece, which comes first on disk.
const LAST_LONG_ENTRY: u8 = 0x40;

/// Where a long-name piece keeps its thirteen units: five in `LDIR_Name1`, six in `LDIR_Name2`
/// and two in `LDIR_Name3`.
const UNIT_OFFSETS: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];

/// **One directory slot, parsed.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// The first name byte is 0: this slot and every slot after it are free, and a reader stops.
    End,
    /// The first name byte is `0xE5`: a free slot, deleted or never used, between used ones.
    Free,
    /// A short entry or a long-name piece.
    Used(DirectoryEntry),
}

/// **A used directory slot**: a short entry, or one piece of a long name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DirectoryEntry {
    /// An 8.3 entry: a file, a directory, `.` or `..`, or the volume label.
    Short(ShortEntry),
    /// Thirteen UTF-16 units of a long name, which sits in the slots ahead of its short entry.
    LongName(LongNameEntry),
}

/// **A short (8.3) directory entry.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShortEntry {
    name: [u8; 11],
    attributes: u8,
    /// `DIR_NTRes`, as stored; only its two lower-case bits are read.
    case: u8,
    first_cluster: u32,
    size_bytes: u32,
    times: Stamp,
}

/// **One piece of a long file name.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LongNameEntry {
    order: u8,
    checksum: u8,
    units: [u16; 13],
}

impl Slot {
    /// **Parse one slot of a directory on a volume of `file_allocation_table_type`.**
    ///
    /// Never panics: every 32 bytes are one of the variants. A short entry's first cluster takes
    /// its high half from `DIR_FstClusHI` only on FAT32; FAT12 and FAT16 leave that word to other
    /// uses, so it is ignored there. The cluster is not checked against any volume here; a reader
    /// that follows it does that.
    pub fn parse(
        slot: &[u8; SLOT_BYTES],
        file_allocation_table_type: FileAllocationTableType,
    ) -> Slot {
        match slot[0] {
            0 => return Slot::End,
            FREE => return Slot::Free,
            _ => {}
        }
        let attributes = slot[11];
        if attributes & LONG_NAME_MASK == LONG_NAME {
            let mut units = [0u16; 13];
            for (unit, at) in units.iter_mut().zip(UNIT_OFFSETS) {
                *unit = u16::from_le_bytes([slot[at], slot[at + 1]]);
            }
            return Slot::Used(DirectoryEntry::LongName(LongNameEntry {
                order: slot[0],
                checksum: slot[13],
                units,
            }));
        }
        let mut name = [0u8; 11];
        name.copy_from_slice(&slot[..11]);
        // `0x05` stands in for a first byte of `0xE5`, which would read as a free slot.
        if name[0] == 0x05 {
            name[0] = FREE;
        }
        let high = match file_allocation_table_type {
            FileAllocationTableType::Fat32 => u32::from(u16::from_le_bytes([slot[20], slot[21]])),
            FileAllocationTableType::Fat12 | FileAllocationTableType::Fat16 => 0,
        };
        let low = u32::from(u16::from_le_bytes([slot[26], slot[27]]));
        Slot::Used(DirectoryEntry::Short(ShortEntry {
            name,
            attributes,
            case: slot[12],
            first_cluster: (high << 16) | low,
            size_bytes: u32::from_le_bytes([slot[28], slot[29], slot[30], slot[31]]),
            times: Stamp::read(slot),
        }))
    }
}

impl ShortEntry {
    /// A short entry from its parts, for the writer's tests.
    #[cfg(test)]
    pub(crate) const fn new(
        name: [u8; 11],
        attributes: u8,
        first_cluster: u32,
        size: u32,
    ) -> ShortEntry {
        ShortEntry {
            name,
            attributes,
            case: 0,
            first_cluster,
            size_bytes: size,
            times: Stamp::ZERO,
        }
    }

    /// The name as stored: eight bytes of base and three of extension, each padded with spaces,
    /// with a stored `0x05` read back as `0xE5`.
    pub const fn name(&self) -> [u8; 11] {
        self.name
    }

    /// **The name as a reader shows it**: [`ShortEntry::name`], with the base, the extension or
    /// both in lower case where the entry's `DIR_NTRes` flags say so. Only ASCII letters change;
    /// the padding and any byte above 0x7F stay as stored. An entry with neither flag reads the
    /// same as [`ShortEntry::name`].
    pub fn cased_name(&self) -> [u8; 11] {
        let mut name = self.name;
        let (base, extension) = name.split_at_mut(8);
        for (part, flag) in [(base, LOWER_CASE_BASE), (extension, LOWER_CASE_EXTENSION)] {
            if self.case & flag != 0 {
                part.make_ascii_lowercase();
            }
        }
        name
    }

    /// `DIR_Attr`, every bit as stored. Crate-private: a caller reads the bits through
    /// [`ShortEntry::user_attributes`], [`ShortEntry::is_directory`] and
    /// [`ShortEntry::is_volume_label`], so no bit's position is part of the interface.
    pub(crate) const fn attributes(&self) -> u8 {
        self.attributes
    }

    /// The user-settable attribute bits of the entry: read-only, hidden, system and archive.
    pub const fn user_attributes(&self) -> Attributes {
        Attributes::of_stored(self.attributes)
    }

    /// Whether the entry is a directory.
    pub const fn is_directory(&self) -> bool {
        self.attributes & DIRECTORY != 0
    }

    /// Whether the entry is the volume label, which names no file and owns no cluster.
    pub const fn is_volume_label(&self) -> bool {
        self.attributes & VOLUME_ID != 0
    }

    /// The first cluster of the entry's chain, or 0 for an empty file and for a `..` whose parent
    /// is the root. Not checked against the volume.
    pub const fn first_cluster(&self) -> Cluster {
        Cluster(self.first_cluster)
    }

    /// The file's length in bytes; 0 for a directory.
    pub const fn size_bytes(&self) -> u32 {
        self.size_bytes
    }

    /// **When the entry was created**, to the second (`DIR_CrtDate`, `DIR_CrtTime` and the odd
    /// second of `DIR_CrtTimeTenth`; the fraction of a second is dropped). `None` for the zero timestamp,
    /// which a writer with no clock stores, and for a field outside its range. Like every FAT
    /// time it has no time zone; see [`CivilDateTime`].
    pub const fn created(&self) -> Option<CivilDateTime> {
        self.times.created()
    }

    /// **When the entry was last written**, to two seconds (`DIR_WrtDate` and `DIR_WrtTime`), or
    /// `None` as for [`ShortEntry::created`].
    pub const fn modified(&self) -> Option<CivilDateTime> {
        self.times.modified()
    }

    /// **The day the entry was last accessed** (`DIR_LstAccDate`), at midnight, since FAT keeps
    /// no access time of day; or `None` as for [`ShortEntry::created`]. This crate's reads stamp
    /// nothing, so only a write moves it.
    pub const fn accessed(&self) -> Option<CivilDateTime> {
        self.times.accessed()
    }
}

impl LongNameEntry {
    /// A piece from its parts, for the long-name assembly proofs and tests.
    #[cfg(any(kani, test))]
    pub(crate) const fn from_parts(order: u8, checksum: u8, units: [u16; 13]) -> LongNameEntry {
        LongNameEntry {
            order,
            checksum,
            units,
        }
    }

    /// The piece's place in its name, counting from 1 at the piece nearest the short entry. The
    /// last-piece bit is cleared; the specification allows 1 to 20, and this value is not checked.
    pub const fn ordinal(&self) -> u8 {
        self.order & !LAST_LONG_ENTRY
    }

    /// Whether this is the name's last piece, which sits first on disk.
    pub const fn is_last(&self) -> bool {
        self.order & LAST_LONG_ENTRY != 0
    }

    /// The checksum of the short name this piece belongs to, as stored.
    pub const fn checksum(&self) -> u8 {
        self.checksum
    }

    /// The piece's thirteen UTF-16 code units, as stored: the name ends at a `0x0000` unit, and
    /// `0xFFFF` pads the rest.
    pub const fn code_units(&self) -> [u16; 13] {
        self.units
    }
}

/// A used slot's index and entry, or the error that ended the read.
pub(crate) type Indexed<E> = Result<(u32, DirectoryEntry), ChainError<E>>;

/// Any slot's index and what it holds, or the error that ended the read.
pub(crate) type IndexedSlot<E> = Result<(u32, Slot), ChainError<E>>;

/// What a directory read walks: the fixed root region, or a chain.
#[derive(Debug, Clone, Copy)]
enum Source {
    /// The next sector to read and the sector the region ends before.
    Region { next: u64, end: u64 },
    /// The chain, the next sector of the cluster at hand, and how many of its sectors are left.
    Chain {
        walk: Walk,
        next: u64,
        remaining: u32,
    },
}

impl Source {
    /// The root directory's sectors: its region on FAT12 and FAT16, its chain on FAT32.
    fn root(boot: &BootSector) -> Source {
        match boot.root_directory() {
            RootDirectory::Region {
                first_sector,
                sectors,
                ..
            } => Source::Region {
                next: first_sector,
                end: first_sector + sectors,
            },
            RootDirectory::Cluster(first) => Source::chain(first.get()),
        }
    }

    /// The sectors of the chain that starts at `first`.
    const fn chain(first: u32) -> Source {
        Source::Chain {
            walk: Walk::new(first),
            next: 0,
            remaining: 0,
        }
    }

    /// **The volume-relative sector to read next**, `None` at the end of the directory, or the
    /// error that ends a chain. A region yields its own sectors; a chain yields each cluster's
    /// sectors in turn, for the clusters the bounded walk yields.
    fn next_sector<L: Links>(
        &mut self,
        links: &mut L,
        boot: &BootSector,
    ) -> Option<Result<u64, ChainError<L::Error>>> {
        match self {
            Source::Region { next, end } => {
                if *next >= *end {
                    return None;
                }
                *next += 1;
                Some(Ok(*next - 1))
            }
            Source::Chain {
                walk,
                next,
                remaining,
            } => {
                if *remaining == 0 {
                    let cluster = match walk.step(links)? {
                        Ok(cluster) => cluster,
                        Err(error) => return Some(Err(error)),
                    };
                    // The walk yields only data clusters, which always have sectors.
                    *next = boot.first_sector_of(cluster)?;
                    *remaining = boot.sectors_per_cluster();
                }
                *remaining -= 1;
                *next += 1;
                Some(Ok(*next - 1))
            }
        }
    }
}

/// **A directory, read slot by slot**: what [`Volume::root_directory`] and [`Volume::directory`]
/// return.
///
/// It yields every used slot in order, skips free ones, and stops at an end slot or at the end
/// of the region or chain. A chain is walked with [`Volume::chain`]'s bound, so the read ends
/// whatever the table holds. After an error it yields nothing more.
#[derive(Debug)]
pub struct Directory<'v, D, const BUFFER_BYTES: usize = { SectorSize::MAXIMUM_BYTES }> {
    volume: &'v mut Volume<D, BUFFER_BYTES>,
    source: Source,
    buffer: [u8; BUFFER_BYTES],
    /// The byte offset of the next slot in `buffer`; one sector or more means a sector is due.
    at: usize,
    done: bool,
    /// The directory's first cluster, 0 for the root.
    first: u32,
    /// The index, from the directory's start, of the slot at `at`.
    index: u32,
}

impl<'v, D: SectorDevice, const BUFFER_BYTES: usize> Directory<'v, D, BUFFER_BYTES> {
    /// The root directory of `volume`.
    pub(crate) fn root(volume: &'v mut Volume<D, BUFFER_BYTES>) -> Directory<'v, D, BUFFER_BYTES> {
        let source = Source::root(volume.boot_sector());
        Directory::new(volume, source, 0)
    }

    /// The directory whose chain starts at `first`.
    pub(crate) fn chain(
        volume: &'v mut Volume<D, BUFFER_BYTES>,
        first: u32,
    ) -> Directory<'v, D, BUFFER_BYTES> {
        Directory::new(volume, Source::chain(first), first)
    }

    fn new(
        volume: &'v mut Volume<D, BUFFER_BYTES>,
        source: Source,
        first: u32,
    ) -> Directory<'v, D, BUFFER_BYTES> {
        Directory {
            volume,
            source,
            buffer: [0; BUFFER_BYTES],
            at: SectorSize::MAXIMUM_BYTES,
            done: false,
            first,
            index: 0,
        }
    }

    /// The first cluster of the directory being read, 0 for the root.
    pub(crate) const fn first_cluster(&self) -> u32 {
        self.first
    }

    /// Read the next sector into the buffer: `false` at the end of the directory.
    fn fill(&mut self) -> Result<bool, ChainError<D::Error>> {
        let boot = *self.volume.boot_sector();
        let Some(sector) = self.source.next_sector(self.volume, &boot) else {
            return Ok(false);
        };
        let size = boot.sector_size().size_bytes();
        self.volume.read_sector(sector?, &mut self.buffer[..size])?;
        self.at = 0;
        Ok(true)
    }

    /// The next used slot with its index from the directory's start, counting free slots. After
    /// the end or an error it returns `None`, whichever way it is called.
    pub(crate) fn advance_indexed(&mut self) -> Option<Indexed<D::Error>> {
        loop {
            match self.advance_slot()? {
                Err(error) => return Some(Err(error)),
                Ok((_, Slot::End)) => return None,
                Ok((_, Slot::Free)) => {}
                Ok((index, Slot::Used(entry))) => return Some(Ok((index, entry))),
            }
        }
    }

    /// **The next slot, free and end slots included**, with its index from the directory's start.
    /// An end slot is the last it yields. After the end slot, the end of the region or chain, or
    /// an error, it returns `None`, whichever way it is called.
    pub(crate) fn advance_slot(&mut self) -> Option<IndexedSlot<D::Error>> {
        if self.done {
            return None;
        }
        let result = self.next_slot();
        if !matches!(result, Some(Ok((_, Slot::Free | Slot::Used(_))))) {
            self.done = true;
        }
        result
    }

    fn next_slot(&mut self) -> Option<IndexedSlot<D::Error>> {
        let size = self.volume.boot_sector().sector_size().size_bytes();
        let file_allocation_table_type = self.volume.boot_sector().file_allocation_table_type();
        if self.at >= size {
            match self.fill() {
                Ok(true) => {}
                Ok(false) => return None,
                Err(error) => return Some(Err(error)),
            }
        }
        let mut slot = [0u8; SLOT_BYTES];
        let end = self.at + SLOT_BYTES;
        slot.copy_from_slice(&self.buffer[self.at..end]);
        self.at = end;
        let index = self.index;
        self.index = self.index.saturating_add(1);
        Some(Ok((index, Slot::parse(&slot, file_allocation_table_type))))
    }
}

impl<D: SectorDevice, const BUFFER_BYTES: usize> Iterator for Directory<'_, D, BUFFER_BYTES> {
    type Item = Result<DirectoryEntry, ChainError<D::Error>>;

    fn next(&mut self) -> Option<Self::Item> {
        Some(self.advance_indexed()?.map(|(_, entry)| entry))
    }
}

#[cfg(kani)]
pub(crate) mod verification;

#[cfg(test)]
mod tests;
