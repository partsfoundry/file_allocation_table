# file_allocation_table

[![check](https://github.com/partsfoundry/file_allocation_table/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/partsfoundry/file_allocation_table/actions/workflows/ci.yml?query=branch%3Amain)
[![proofs](https://github.com/partsfoundry/file_allocation_table/actions/workflows/proofs.yml/badge.svg?branch=main)](https://github.com/partsfoundry/file_allocation_table/actions/workflows/proofs.yml?query=branch%3Amain)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/partsfoundry/file_allocation_table#license)
[![minimum Rust version](https://img.shields.io/badge/rust-1.88%2B-blue.svg)](https://github.com/partsfoundry/file_allocation_table/blob/main/Cargo.toml)

File Allocation Table (FAT) volumes as pure computation, in all three widths: FAT12, FAT16 and
FAT32. The crate reads, writes and formats volumes, long file names included, through a sector
interface you implement. It suits code that runs before a heap exists, such as a bootloader or a
kernel, or any program that reads a disk it cannot trust.

- No I/O, no allocator (`no_std`), no `unsafe`, and no dependency by default.
- Kani, a model checker, proves the on-disk parsers free of panics and out-of-bounds reads over
  inputs up to a stated size: boot sector, table entries, directory slots, long names,
  partition table and file system information sector. Each proof ships with a patch that breaks
  the code and makes the proof fail.
- FAT12, FAT16 and FAT32 write and format with no allocator, on sectors of 512 to 4,096 bytes.
- The format picks the type and the cluster size from the specification's tables.
- `VolumeLayout` lays out an Extensible Firmware Interface (EFI) system partition holding one boot
  file, without a device, in one pass.

[How it differs](#how-it-differs-from-fatfs-embedded-sdmmc-and-hadris-fat) compares it with fatfs,
embedded-sdmmc and hadris-fat.

## What it does

- Read. `Volume::open` checks the boot sector, types the volume by its cluster count as the
  specification does, and reads directories, long names, paths and file bytes. A `MasterBootRecord`
  lists the partitions of a disk. `Partition::restrict_device` shows one partition as a read-only
  device for `Volume::open`.
- Write. Open a `WritableVolume` with a `Clock`; a read-only `Volume` has no write methods and
  takes no clock. Create, write, extend, truncate, rename and remove files; make and remove
  directories; set attributes (read-only, hidden, system, archive); read and change the volume
  label. A name that is not 8.3 gets long-name slots and a short alias: `readme.txt` gets
  `README.TXT`, and a name that differs by more than case gets a numbered alias. The first change
  clears the clean-shutdown bit, and
  `WritableVolume::mark_clean` sets it again and updates the hints in the FAT32 file system
  information sector.
- Format. `FormatPlan` lays out an empty volume of any size and sector size (512 to 4096 bytes),
  with the cluster size, serial number and label of your choice. Left to choose, it picks the type
  and the cluster size by the volume's size from the specification's tables, as Windows does.
  That is FAT12 to about 4 MiB, then FAT16 below 512 MiB with clusters of 1 to 8 KiB. FAT32 takes
  over from there with 4 KiB clusters, growing to 32 KiB above 32 GiB. `mkfs.fat` picks the same
  FAT32 clusters. `VolumeLayout` lays out the EFI system partition: FAT32, 512-byte sectors,
  4096-byte clusters and one boot file, with its constants in `efi_system_partition`. It needs
  at least 65,525 clusters, about 256 MiB, and refuses a smaller partition with `NotFat32`.

## EXAMPLES

```rust
//! **Format a volume in memory, write a file into a directory, and read it back by path.**

use std::io::ErrorKind;

use file_allocation_table::{
    Attributes, DirectoryCluster, FormatOptions, FormatPlan, NoClock, SectorDevice, SectorSize,
    WritableSectorDevice, WritableVolume,
};

/// A volume held in memory. A real caller wraps a block device the same way.
struct Memory(Vec<u8>);

impl Memory {
    /// Sector `index`'s bytes, or the error a read past the end gets.
    fn sector(&mut self, index: u64) -> Result<&mut [u8], std::io::Error> {
        let start = usize::try_from(index).map_err(|_| ErrorKind::InvalidInput)? * 512;
        Ok(self
            .0
            .get_mut(start..start + 512)
            .ok_or(ErrorKind::UnexpectedEof)?)
    }
}

impl SectorDevice for Memory {
    type Error = std::io::Error;

    fn sector_size(&self) -> SectorSize {
        SectorSize::Bytes512
    }

    fn read_sector(&mut self, index: u64, buffer: &mut [u8]) -> Result<(), Self::Error> {
        buffer.copy_from_slice(self.sector(index)?);
        Ok(())
    }
}

impl WritableSectorDevice for Memory {
    fn write_sector(&mut self, index: u64, buffer: &[u8]) -> Result<(), Self::Error> {
        self.sector(index)?.copy_from_slice(buffer);
        Ok(())
    }
}

fn main() -> Result<(), Box<dyn core::error::Error>> {
    // Format 8 MiB. The size makes it FAT16 with 1 KiB clusters; about 4 MiB or less makes FAT12,
    // and 512 MiB or more makes FAT32.
    let sectors = 16 * 1024;
    let options = FormatOptions::new(SectorSize::Bytes512, sectors).with_label("EXAMPLE")?;
    let format = FormatPlan::new(options, &mut NoClock)?;
    let mut device = Memory(vec![0; sectors as usize * 512]);
    format.write_to(&mut device)?;

    // Open it, make a directory and a file with a long name, and write some bytes.
    let mut volume = WritableVolume::open(device, NoClock)?;
    let docs = volume.create_directory(DirectoryCluster::ROOT, "Documents")?;
    let inside = docs
        .directory_cluster()
        .ok_or("a directory names its cluster")?;
    let file = volume.create_file(inside, "A long file name.txt")?;
    volume.open_file_writer(&file)?.write(b"hello, volume")?;
    let stored = volume.get_mut().lookup("Documents/A long file name.txt")?;
    volume.set_attributes(&stored, Attributes::ARCHIVE | Attributes::HIDDEN)?;
    volume.mark_clean()?;

    // Read it back by path, as another program would.
    let reader = volume.get_mut();
    let entry = reader.lookup("documents/A LONG FILE NAME.TXT")?;
    let mut bytes = [0u8; 32];
    let read = reader.open_file_reader(&entry)?.read(&mut bytes)?;
    assert_eq!(&bytes[..read], b"hello, volume");
    let label = reader.volume_label()?.ok_or("the volume has a label")?;
    assert_eq!(label.trim_ascii_end(), b"EXAMPLE");
    Ok(())
}
```

`cargo run --example memory` runs this example, `examples/memory.rs`, as does a documentation test. `lookup` splits a path at `/` or `\` and skips
an empty component, as from a leading, trailing or doubled separator. A name may not end in a dot or
a space: Windows and Linux strip those, and this crate refuses with `NameRefused` instead. Every write goes through a `WritableVolume`,
which needs a `Clock`. `NoClock` is the explicit "no time", and the entries it stamps carry the zero
timestamp. `VolumeLayout::new` takes a clock and a `VolumeLayoutOptions`: the sector count and, if you
choose, the hidden sectors, the volume identifier, a label and the boot file's name and size. Write
sectors `0..metadata_sectors()` from `fill_sector`, then the file's bytes from `file_first_sector()`
on, `file_sectors()` long.

A `PartitionDevice` only reads, and `Partition::restrict_device` makes one. To write inside a partition, wrap the whole-disk device in a small
device of your own. It adds the partition's first sector to every index, and the volume opens
through it. The example below does this.

```rust
use file_allocation_table::{
    DirectoryCluster, NoClock, Partition, SectorDevice, SectorSize, WritableSectorDevice,
    WritableVolume,
};

/// Shows a disk from sector `first` on, as a device whose sector 0 is that sector.
struct Offset<D> {
    device: D,
    first: u64,
}

impl<D: SectorDevice> SectorDevice for Offset<D> {
    type Error = D::Error;

    fn sector_size(&self) -> SectorSize {
        self.device.sector_size()
    }

    fn read_sector(&mut self, index: u64, buffer: &mut [u8]) -> Result<(), D::Error> {
        self.device.read_sector(self.first + index, buffer)
    }
}

impl<D: WritableSectorDevice> WritableSectorDevice for Offset<D> {
    fn write_sector(&mut self, index: u64, buffer: &[u8]) -> Result<(), D::Error> {
        self.device.write_sector(self.first + index, buffer)
    }
}

/// Make a file in the volume inside `partition`, which `MasterBootRecord::partitions` yielded.
fn create_in_partition<D: WritableSectorDevice>(disk: D, partition: Partition) {
    let first = partition.first_sector();
    let Ok(mut volume) = WritableVolume::open(Offset { device: disk, first }, NoClock) else {
        return;
    };
    let _ = volume.create_file(DirectoryCluster::ROOT, "NOTE.TXT");
}
```

This `Offset` does not stop a write past the partition's last sector, which would land in the next
partition. A caller that cannot trust the volume's boot sector checks each index against
`Partition::sector_count` before it writes.

Every error enum is `#[non_exhaustive]`, so a match on one needs a wildcard arm. Every error type
implements `Display` and `core::error::Error` with no allocator, and `source()` returns the error it
wraps.

`examples/image.rs` is a host program over an image file. It makes a `std::fs::File` a sector
device, stamps writes with the host's clock as UTC, and prints a volume's tree.

The commands read and write paths relative to the current directory. From a scratch directory,
point `cargo` at this crate's manifest. `format disk.img 64` makes a 64 MiB image.

```sh
crate=path/to/file_allocation_table
cargo run --manifest-path "$crate/Cargo.toml" --example image -- format disk.img 64
cargo run --manifest-path "$crate/Cargo.toml" --example image -- put disk.img notes.txt
cargo run --manifest-path "$crate/Cargo.toml" --example image -- list disk.img
```

## What is proven

Kani harnesses prove, over every input they can unroll, the properties below.

`cargo build` builds the crate and `cargo test` runs its unit tests, integration tests and
documentation tests in well under a minute. The proofs need Kani, which `rustup` does not install.
Run `cargo install --locked kani-verifier --version 0.68.0`, then `cargo kani setup`. The setup
step downloads a model checker, so it needs network access. CI uses version 0.68.0, and another
version may verify differently. `cargo kani setup` also installs the nightly toolchain that Kani pins. After that, `cargo kani` from the
crate's directory runs all 35 harnesses, one at a time; the whole run takes 15 to 30 minutes and
needs about 5 gigabytes of memory. Kani warns of two unsupported constructs, `caller_location` and
a foreign function; a harness fails if it can reach either, so a passing run shows it cannot. `cargo kani --harness <name>` runs one. A test fails when that count and the source differ.

- Hostile input. No parse step panics or reads outside the volume: the boot sector and its
  geometry fields for every 512-byte sector, with or without `with_small_fat32`, FAT entries,
  directory slots, long-name runs, the partition table and the file system information sector. A cluster chain walk cannot loop. It ends
  within the volume's cluster count.
- Writes. A stored table entry reads back and disturbs nothing else. Allocation takes one free
  cluster and changes nothing else. A release frees only the chain it received and never a bad
  cluster. A cut keeps exactly the head of the chain. A partial sector write keeps the head, zeroes
  the slack and lands the bytes. A write extends the chain to the size it needs.
- Names. The long-name checksum equals the specification's loop for every short name. Every
  long-name run is well formed. Every alias is a legal short name that carries its number, and
  reads back to that number, which is how one read of a directory finds every number taken. The
  first free number of an alias window is the least one not marked. The finder takes the first
  run of free slots.
- Format. A geometry the format computes parses back as the same type, clusters, table size
  and data start.
- Attributes and labels. Setting attributes changes the four user bits and nothing else, and
  never makes a long-name piece; an accepted label is legal bytes then spaces.

Each harness has a falsification record at `falsifications/<module.path>.<harness>.patch`. Applying
it with `patch -p1 --no-backup-if-mismatch` from the crate root (the flag stops an offset from leaving a `.orig` file beside the source) makes that harness fail at its own assertion, which shows
the proof checks something. Kani bounds what it unrolls: the model volumes are a few clusters, and
the format proof covers clusters of 1 to 8 sectors. The tests against rust-fatfs cover whole images.

The tests compare against rust-fatfs (the `lamfat` dev-dependency), an independent FAT library.
Each library writes trees on FAT12, FAT16 and FAT32 volumes, and the other must read them, name for
name and byte for byte. If the host has `fsck.fat` or `fsck_msdos`, every image must pass
`fsck -n`. If the host has `mkfs.fat`, its FAT12 and FAT16 volumes take this crate's writer, and
so does a FAT32 volume under 65525 clusters opened with `with_small_fat32`. If the host has mtools,
it lists and reads what this crate writes, and this crate reads and writes beside what `mmd` and
`mcopy` write. On a host without one of these tools, its tests pass without comparing;
`cargo test -- --nocapture` prints which ones it skipped, and
`FILE_ALLOCATION_TABLE_REQUIRE_TOOLS=1` makes each skip a failure instead.

`tests/the_generated_trees_agree.rs` builds trees from a seed: deep directories, short, long and
non-ASCII names, names that share a prefix and so need numbered aliases, file sizes on either
side of a cluster boundary, interleaved writes, cuts and removals that fragment the volume,
directories grown past one cluster, and volumes near the FAT12/16 and FAT16/32 boundaries. This
crate, rust-fatfs and mtools each write every tree; the other libraries, `fsck -n` and `mcopy` then
read it back. A failing case prints its seed and the command that replays it.
`FILE_ALLOCATION_TABLE_GENERATED_CASES` sets how many cases run (12 by default) and
`FILE_ALLOCATION_TABLE_GENERATED_FIRST_SEED` the first seed (1 by default).

What runs where:

- `cargo test` on any host runs every test, and skips the comparisons whose tool is missing.
- On each pull request, the shared check runs `cargo test` on a runner without dosfstools or
  mtools. The `tools` job in `ci.yml` installs both and runs `cargo test` again with
  `FILE_ALLOCATION_TABLE_REQUIRE_TOOLS=1`, so every comparison runs, the 12 generated cases among
  them.
- Once a week, the `generated-trees` job in `weekly.yml` runs 1000 generated cases with both tools
  installed, from a first seed that changes with the week.

The crate reads two FAT32 images that a macOS host formatted and wrote, to their
recorded hashes. An ignored test, `cargo test -- --ignored`, writes an EFI
image. On macOS, `fsck_msdos` checks it and `hdiutil` attaches it to read it back; elsewhere it
only writes it.

Two cargo-fuzz targets in the repository's `fuzz/` directory, which the crates.io package leaves
out, reach what the proofs bound. `file_allocation_table_boot_sector` reads an arbitrary volume at
each sector size and walks its directories, chains and files. `file_allocation_table_writer` runs
arbitrary writes, renames and removals on a hostile image or on a volume the crate formatted. Run
one with `cargo +nightly fuzz run <target>`; the weekly fuzz job runs both for a bounded time.

## The embedded-io traits

The `embedded-io-07` feature, off by default, implements the `embedded-io` 0.7 traits: a
`FileReader` is `Read` and `Seek`, and a `FileWriter` is `Write` and `Seek`, so a file plugs into
any crate written against those traits. Turn it on with
`features = ["embedded-io-07"]` on the dependency, and add `embedded-io = "0.7"` beside it to name
the traits; the crate does not re-export them. docs.rs builds with the feature on. A later `embedded-io` major version will get a feature of its own beside
this one, so a caller on either version is served.

```rust,ignore
use embedded_io::{Read, Seek, SeekFrom};
use file_allocation_table::{
    DirectoryCluster, FormatOptions, FormatPlan, NoClock, SectorSize, WritableVolume,
};

// `Memory` is the device of the first example. Its error implements `core::error::Error`,
// which `embedded_io::Error` requires.
/// Any `embedded-io` writer, such as a file on this crate's volume.
fn greet<W: embedded_io::Write>(out: &mut W) -> Result<(), W::Error> {
    out.write_all(b"hello, ")?;
    out.write_all(b"embedded-io")
}

fn main() -> Result<(), Box<dyn core::error::Error>> {
    let sectors = 16 * 1024;
    let options = FormatOptions::new(SectorSize::Bytes512, sectors);
    let mut device = Memory(vec![0; sectors as usize * 512]);
    let format = FormatPlan::new(options, &mut NoClock)?;
    format.write_to(&mut device)?;
    let mut volume = WritableVolume::open(device, NoClock)?;
    let file = volume.create_file(DirectoryCluster::ROOT, "GREETING.TXT")?;

    greet(&mut volume.open_file_writer(&file)?)?;

    let volume = volume.get_mut();
    let entry = volume.lookup("GREETING.TXT")?;
    let mut reader = volume.open_file_reader(&entry)?;
    reader.seek(SeekFrom::End(-11))?;
    let mut bytes = [0u8; 11];
    reader.read_exact(&mut bytes)?;
    assert_eq!(&bytes, b"embedded-io");
    Ok(())
}
```

`cargo test --features embedded-io-07` runs a copy of this example in
`tests/the_embedded_io_traits_read_write_and_seek.rs`, and that file's
`the_readme_carries_this_example` test holds the two copies equal. Each trait method calls the
inherent method of the same purpose; docs.rs gives the seek rules and the `ErrorKind` of each error.

## Footprint

The crate allocates nothing; every byte below lives where the caller puts the value or on the stack
of the call. A `Volume` or a `WritableVolume` is 4,288 bytes plus the device, most of it one sector
buffer of 4,096 bytes, the largest sector size. A `Directory` or a `FileReader` borrows the volume
and holds its own buffer, 4,160 and 4,152 bytes. A `FileWriter` is 96 bytes, a `NamedEntry` 576 (it
holds the long name), a `FormatPlan` 64 and a `VolumeLayout` 624. These are the sizes on a 64-bit
host. `Volume::open_with_buffer` with a buffer of 512 bytes, enough for 512-byte sectors, takes
3,584 bytes off the volume, each `Directory` and each `FileReader`. The write paths put sector-sized arrays on the stack for each call. Measured on x86-64 in a
release build, a thread that formats a volume and then creates a directory and a file, writes
10,000 bytes, renames, looks up and reads needed about 40 KiB of stack, the volume itself included.

A FAT32 directory holds at most 65,536 entries, and the next create fails with `DirectoryFull`.
Filling one in memory took 255 seconds in a release build on x86-64; the time grows with the
square of the count, as BUGS says.

## BUGS

- Not crash-atomic, and there is no journal, since FAT has none. The crate orders its writes so a
  crash leaks a cluster and never shares one, with one exception. A rename writes the new entry
  before it frees the old one, so a crash between the two leaves two entries naming one chain.
  `fsck.fat` reports that as shared clusters. The other order would lose the file on the same
  crash. A directory grows by a cluster that is zeroed before it is linked, so a crash never shows
  a directory the bytes a device held there. A write has no barrier: the device decides when a
  write reaches the medium.
- Write amplification. Every new cluster costs table writes, so small clusters multiply the
  writes: measured in memory, one-sector clusters cost 5.0 sector writes per data sector and
  eight-sector clusters cost 1.5. The default cluster grows with the volume, so the higher figure
  falls on a FAT12 volume of a few MiB, or on one formatted with one-sector clusters on purpose.
- Time. Every writer needs a clock. FAT stores a date and time of day with no time zone, and the
  crate expects the clock to supply Coordinated Universal Time (UTC). The crate stores what the
  clock reports, so it cannot check that a clock gives UTC. A reader that treats FAT times as
  local, such as Windows, shows UTC as local time. `CivilDateTime::new` refuses a date no calendar
  holds, and a year outside 1980 to 2107 fails with `TimeOutOfRange` before the crate writes a
  byte. A stored date no calendar holds reads as `None`. A clock with no time gives the zero
  timestamp, which reads back as `None`. A write sets the write and access times, a new entry gets
  its creation time, a rename keeps the times, and a read takes no clock. An entry's `created`,
  `modified` and `accessed` read them back: the creation time to the second, the write time to two
  seconds, and the access date at midnight, since FAT keeps no access time of day. No call sets a
  time directly; a copy sets the clock to its source's times before `create_file` and before its
  last `write`.
- An entry is a copy of its directory slot at the time it was read, and a write does not update it,
  so look the entry up again after a write. Opening a reader or a writer, a rename, a removal or
  an attribute change through a stale entry refuses with `EntryChanged`.
- The crate refuses a name with a character outside the Basic Multilingual Plane. It stores a
  lower-case 8.3 name as a long name, since it writes no lower-case flag. It reads the flags that
  Windows and Linux write: `cased_short_name` shows such a name in lower case, and `short_name`
  keeps the stored bytes. A rename drops the flags with the old name.
- Names compare by simple Unicode upper-casing, not the volume's code page or upcase table.
- A create, a rename or a new directory reads the whole directory it writes into once: one pass
  checks the name, numbers the alias and finds the free slots. Filling one directory with n
  entries therefore costs on the order of n squared sector reads, as it does in rust-fatfs. The
  figures below count the sectors read and written on a 128 MiB FAT32 volume held in memory,
  formatted with one sector to the cluster. A real device adds its own time to every sector, and the
  crate keeps no cache of directory sectors. Each pair is this writer, then the writer that read
  the directory once per candidate alias and once per slot.
  - 1,000 short (8.3) names in one directory: 34,000 reads, against 569,000.
  - 1,000 long names with distinct first characters: 133,000 reads, against 3.3 million.
  - 1,000 long names that share their first six characters, so that every alias collides:
    101,000 reads and 0.3 seconds, against 33.8 million reads and 24 seconds. rust-fatfs takes
    1.7 seconds for the same names on the same host. A test holds 500 such names to 34,000
    reads; they take 25,000, against 4.4 million.
  - An alias numbered past 1,024 costs one more read of the directory for each further 1,024
    numbers.
- Sequential writes. A new cluster's end mark and the link to it share one write to each of the
  two table copies when they sit in one table sector. A 4 MiB file written in 64 KiB pieces takes
  3.0 sector writes per data sector at one sector to the cluster, and 1.26 at eight. With the end
  mark and the link as separate writes it took 5.0 and 1.51. A test holds the first figure to
  3.1. Every `write` call also reads and rewrites the file's directory entry, so small calls cost
  more: 4 MiB in 100-byte calls takes 11.5 writes and 15.6 reads per data sector, against 11.7
  and 15.9. Pass whole sectors where you can.
- `Volume::open` refuses a FAT32 layout under 65525 clusters, which `mkfs.fat -F 32` makes with a
  warning, because Linux reads it as FAT32 and the specification as FAT16. `Volume::open_with`
  and `OpenOptions::new().with_small_fat32(true)` read it as FAT32, as Linux does.
- The reader does not follow extended partitions and reads no Globally Unique Identifier (GUID)
  partition table.
- The `embedded-io` traits need a device whose error implements `core::error::Error`, since
  `embedded_io::Error` requires that of the error a trait returns. A device whose error is `()`
  keeps the inherent `read`, `write` and `set_position`.
- exFAT is out of scope; it is a sibling crate's job.

## How it differs from fatfs, embedded-sdmmc and hadris-fat

- fatfs is the most downloaded FAT crate. It has `std::io` traits, a time provider, code-page
  conversion for short names and years of users. Its last release, 0.3.6 of January 2023, builds
  under `no_std` only through `core_io` on a nightly compiler, with `unsafe` code, and needs
  `alloc` for long names. Its main branch, unreleased but republished as `lamfat` 0.4.3, drops
  `core_io` and `unsafe`, and writes long names and formats FAT12 with no allocator. Against both,
  this crate adds the proofs, a sector interface in place of I/O traits, and no dependency.
- embedded-sdmmc 0.10.0 brings a Secure Digital (SD) card driver, a one-block cache and the
  `embedded-io` traits, with no allocator. It takes 512-byte sectors only, refuses FAT12, creates
  only 8.3 names, has no formatter and has `unsafe` code.
- hadris-fat 3.0.0-rc.4, a release candidate (2.5.0 is stable), is the nearest design and the
  broadest. One crate reads, writes, formats and checks FAT12, FAT16, FAT32 and exFAT, sync or
  async, and its hadris-fat-raw 0.3.1 holds codecs free of I/O with Kani proofs. Its embedded driver
  and its formatter need no allocator, but that driver takes 512-byte blocks only, and the `FatFs`
  driver for other sizes needs `alloc`. hadris-fat-raw implements bytemuck's `unsafe` marker
  traits, and neither package holds a falsification patch. This crate adds sectors up to 4,096 bytes
  with no allocator, no `unsafe`, no dependency, a falsification patch per proof and the EFI layout.
- What this crate lacks: exFAT, a checker, async forms, `std::io` traits, code-page conversion for
  short names, a driver or a cache, a partition table writer, a GUID partition table reader, and the users the crates above
  have. It has the `embedded-io` traits behind a feature.

## Minimum Rust version

Rust 1.88.

## License

Licensed under either of the MIT license ([LICENSE-MIT](LICENSE-MIT)) or the Apache License,
Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE)), at your option.
