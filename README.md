# file_allocation_table

[![crates.io](https://img.shields.io/crates/v/file_allocation_table.svg)](https://crates.io/crates/file_allocation_table)
[![docs.rs](https://img.shields.io/docsrs/file_allocation_table)](https://docs.rs/file_allocation_table)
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

Add it to a project with Cargo:

```sh
cargo add file_allocation_table
```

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

Kani, a model checker, proves the properties this crate claims, over every input each harness
can unroll, and each proof ships with a falsification patch that breaks the code and makes the
proof fail. `cargo kani` from the crate's directory runs all 35 harnesses, one at a time.
[`docs/what-is-proven.md`](https://github.com/partsfoundry/file_allocation_table/blob/main/docs/what-is-proven.md)
carries each property, the setup Kani needs, the comparisons with rust-fatfs, dosfstools and
mtools, the two macOS images and the two fuzz targets.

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

The crate is not crash-atomic and keeps no journal. Its writes amplify, and filling a directory
costs sector reads on the order of the square of its entry count. Every writer also needs a
clock that reports Coordinated Universal Time (UTC), and FAT stores a local-looking date with no
zone. The measured figures, the write ordering a crash can leave, and every other known limit
are in
[`docs/bugs.md`](https://github.com/partsfoundry/file_allocation_table/blob/main/docs/bugs.md).

## How it differs from fatfs, embedded-sdmmc and hadris-fat

`fatfs` 0.3.6, `lamfat` 0.5.0, `embedded-sdmmc` 0.10.0, `hadris-fat` 3.0.0-rc.5 and
`hadris-fat-raw` 0.3.2 are the crates this one differs from, each read at the version named.
[`docs/how-it-differs.md`](https://github.com/partsfoundry/file_allocation_table/blob/main/docs/how-it-differs.md)
says where each one stops and what this crate lacks.

The versions named here are the ones read, on the dates in
[`docs/compared-crates.toml`](https://github.com/partsfoundry/file_allocation_table/blob/main/docs/compared-crates.toml).

## Minimum Rust version

Rust 1.88.

## License

Licensed under either of the MIT license ([LICENSE-MIT](LICENSE-MIT)) or the Apache License,
Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE)), at your option.
