#![no_std]
#![forbid(unsafe_code)]
// docs.rs builds with `--cfg docsrs` on nightly, which is what lets a trait impl show its feature.
#![cfg_attr(docsrs, feature(doc_cfg))]
//! **A File Allocation Table (FAT) filesystem, sans I/O**, in all three widths (FAT12, FAT16 and
//! FAT32) and in three parts: a reader, a writer and a format.
//!
//! It has no I/O, no allocator, no `unsafe` and, by default, no dependency, so it runs before a heap
//! exists. Kani, a model checker, proves the parsers of the boot sector, table entries, directory
//! slots, long names, partition table and file system information sector free of panics and
//! out-of-bounds reads over inputs up to a stated size, and each proof ships with a patch that
//! breaks the code and makes the proof fail. It writes and
//! formats all three widths on sectors of 512 to 4,096 bytes, picks the type and the cluster size
//! from the specification's tables, and lays out an Extensible Firmware Interface (EFI) system
//! partition. The [README](https://github.com/partsfoundry/file_allocation_table#how-it-differs-from-fatfs-embedded-sdmmc-and-hadris-fat)
//! compares it with fatfs, embedded-sdmmc and hadris-fat.
//!

//! The reader opens a volume through [`SectorDevice`], a trait the caller implements over any
//! device that reads whole sectors. [`BootSector::read`] reads and checks the boot sector and its
//! parameter block (`BPB` in the specification), and types the volume by its cluster count as the
//! specification does (see [`FileAllocationTableType`]). Every field is treated as hostile: a parse never
//! panics and never reads out of bounds, and what it accepts has its regions in order inside the
//! volume.
//!
//! [`Volume`] holds the device and the boot sector and reads the rest. It decodes the file
//! allocation table entry by entry ([`TableEntry`]), walks a cluster chain with [`Volume::chain`],
//! and reads a directory slot by slot ([`Volume::root_directory`], [`Volume::directory`]). A chain
//! walk yields at most as many clusters as the volume holds, so no table contents can make it
//! loop, and every read it makes lies inside the volume the boot sector describes.
//! [`Volume::root_named_entries`] and [`Volume::named_entries`] read a directory as files: each
//! short entry comes with its long name ([`LongFileName`]), assembled from the pieces ahead of it
//! and accepted only when their ordinals, padding and checksum are the specification's.
//!
//! [`Volume::lookup`] finds an entry by path, without regard to case, by long name or short name.
//! [`Volume::open_file_reader`] opens one for reading as a [`FileReader`], which reads through the
//! chain and never returns a byte past the entry's size. A whole-disk image opens through
//! [`MasterBootRecord`]: [`Partition::restrict_device`] shows one partition as a device of its own,
//! and [`Volume::open`] opens the volume inside it.
//!
//! Writes go through [`WritableVolume`], a [`Volume`] with the [`Clock`] its writes stamp with;
//! [`NoClock`] is the explicit "no time". A clock supplies UTC, since FAT stores no time zone (see
//! [`Clock`]). A read stamps nothing and takes no clock. It orders every write so a crash leaks a
//! cluster and never shares one, except during a rename: that writes the new entry before it frees
//! the old one, so a crash between the two leaves two entries on one chain
//! ([`WritableVolume::mark_clean`] writes the hints in the FAT32 file system information sector and
//! sets the clean-shutdown bit again, [`Volume::is_clean`]). It makes and writes files and directories (a name that is not 8.3 gets
//! long-name slots and a numbered alias), renames, sets attributes and the label, and grows a full
//! directory except FAT12's and FAT16's fixed root. Each returns a [`WriteError`].
//!
//! [`FormatPlan`] lays out an empty volume of any size, as sectors a caller writes.
//! [`VolumeLayout`] lays out one shape through the same sizing and boot sector: a FAT32 EFI
//! (Extensible Firmware Interface) system partition holding one boot file at `\EFI\BOOT\<name>`.
//! [`efi_system_partition`] holds that shape's constants, and a volume below
//! [`efi_system_partition::MINIMUM_FAT32_CLUSTERS`] is refused.

//! # Examples
//!
//! The README carries the same example, and `examples/memory.rs` runs it.
//!
//! ```
#![doc = include_str!("../examples/memory.rs")]
//! ```

//! # Features
//!
//! - `embedded-io-07`, off by default: [`FileReader`] implements the `embedded-io` 0.7 traits
//!   `Read` and `Seek`, and [`FileWriter`] implements `Write` and `Seek`. Without it the crate
//!   has no dependency.

//! # BUGS
//!
//! - [`VolumeLayout`] numbers a long boot file name's alias `~1`, right only while `EFI\BOOT`
//!   holds that one file.
//! - [`FormatPlan`] and [`VolumeLayout`] write the free-cluster count of the file system
//!   information sector once. After that only [`WritableVolume::mark_clean`] keeps it; a volume
//!   dropped without `mark_clean` leaves a stale hint, which the specification lets a driver
//!   tolerate and `fsck.fat` reports.
//! - The backup copy of the file system information sector in the backup boot area is never
//!   updated, as with Linux's driver.
//! - The bytes of a file's last cluster past its end hold whatever the device held. No read through
//!   the crate returns them, but a raw read of the image does; write zeros first if that matters.
//! - A write has no barrier: the crate orders its writes and the device decides when each reaches
//!   the medium. A failure between the writes of one table entry's copies leaves the copies
//!   unequal.
//! - A name with a character outside the Basic Multilingual Plane is refused, and a lower-case 8.3
//!   name is stored as a long name, since the crate writes no lower-case flag.
//! - A slot lookup walks its directory's chain from the place the last lookup there reached, or
//!   from the start when the slot lies before it or the table changed since.
//! - FAT stores no time zone. The crate stores what its clock reports, expected to be UTC, and
//!   refuses a time outside 1980 to 2107. A reader that treats FAT times as local shows UTC values.
//! - A file's bytes are read by cluster chain only; there is no cache above the sector and a
//!   backwards seek walks the chain again from its start.
//! - Names compare by simple Unicode upper-casing, not the volume's code page or upcase table, and
//!   a short name's bytes above 0x7F (an Original Equipment Manufacturer (OEM) code page) match
//!   only themselves.
//! - The Master Boot Record (MBR) reader does not follow extended partitions, and reads no Globally
//!   Unique Identifier (GUID) partition table. Partition sectors are in the device's own sectors,
//!   which is 512 bytes for the tools that wrote the tables this was tested against.
//! - A long name is compared by its UTF-16 code units as stored; a lone surrogate is not an error.
//! - A directory read follows only the table the reader picks (FAT32's live table, or the first),
//!   and never compares the mirrors.
//! - A loop in a hostile table stops a chain walk only at the volume's cluster count: on a FAT32
//!   volume claiming 268 million clusters, that many table reads, nearly all from the cached
//!   sector.
//! - A boot sector is checked against itself, never against the device's length, which the
//!   [`SectorDevice`] trait does not report; a read past the end is the device's error to return.
//! - A FAT32 layout under 65525 clusters, which Linux reads as FAT32 and the specification as
//!   FAT16, is refused unless [`OpenOptions::with_small_fat32`] asks for the Linux reading.
//! - Not crash-atomic and no journal, which is FAT.

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExample;

mod allocation;
mod attributes;
mod boot_sector;
mod directory;
mod directory_writer;
#[doc(alias = "extensible firmware interface system partition")]
pub mod efi_system_partition;
#[cfg(feature = "embedded-io-07")]
mod embedded_io_07;
mod error_display;
mod file;
mod file_system_information;
mod file_writer;
mod format;
mod label;
mod long_name;
mod long_name_assembly;
mod lookup;
mod master_boot_record;
mod named_entry;
mod reader;
mod sector;
mod table;
mod time;
mod volume;
mod writable_volume;
mod write_cursor;

pub use attributes::Attributes;
pub use boot_sector::{
    BootSector, FileAllocationTableType, OpenOptions, ParseError, ReadError, RootDirectory,
};
pub use directory::{Directory, DirectoryEntry, LongNameEntry, SLOT_BYTES, ShortEntry, Slot};
pub use file::{FileReadError, FileReader, OpenError};
pub use file_system_information::{FileSystemInformation, FileSystemInformationError};
pub use file_writer::FileWriter;
pub use format::{FillError, FormatError, FormatOptions, FormatPlan};
pub use label::VolumeLabel;
pub use long_name_assembly::{LongFileName, LongFileNameError};
pub use lookup::LookupError;
pub use master_boot_record::{
    MasterBootRecord, MasterBootRecordError, MasterBootRecordReadError, PARTITION_COUNT, Partition,
    PartitionDevice, PartitionError,
};
pub use named_entry::{NamedEntries, NamedEntry};
pub use reader::{Chain, ChainError, Cluster, DirectoryCluster, Volume};
pub use sector::{SectorDevice, SectorSize, WritableSectorDevice};
pub use table::TableEntry;
pub use time::{CivilDateTime, CivilDateTimeError, Clock, NoClock};
pub use volume::{LayoutError, VolumeLayout, VolumeLayoutOptions};
pub use writable_volume::WritableVolume;
pub use write_cursor::WriteError;
