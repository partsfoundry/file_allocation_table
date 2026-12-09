# Changelog

Dates are UTC. One line per release, what changed and why, so a reader of the diff has the
sentence beside it.

## 0.2.0

- Every count of bytes is named with a quantity word before `_bytes`. Breaking: `SectorSize::bytes`
  is now `SectorSize::size_bytes`, and the `buffer_bytes` field of `ReadError::SectorLargerThanBuffer`
  is now `buffer_size_bytes`. No deprecated spellings remain. Private helpers follow the same rule
  (`entry_bytes` is `entry_size_bytes`).

## 0.1.0

- First release. Reads, writes and formats File Allocation Table (FAT) volumes in all three widths
  (FAT12, FAT16 and FAT32) as pure computation, with `no_std`, no allocator, no `unsafe` and no
  dependency by default. The caller implements the sector device, and a `Volume`,
  `WritableVolume`, `Directory` and `FileReader` take the length of their sector buffer as a const
  parameter, 4,096 bytes by default.
- The reader covers the boot sector, cluster chains, directories, long file names, paths and file
  bytes, and honors the lower-case flags of a short name. A volume under 65,525 clusters opens as
  FAT32 when the caller asks. `MasterBootRecord` lists the partitions of a disk, and
  `Partition::restrict_device` shows one as a read-only device.
- The writer creates, writes, extends, truncates, renames and removes files and directories, sets
  attributes and the label, and marks the volume clean. A name that is 8.3 but for its case keeps
  a plain alias. `WritableVolume::get_ref` and `get_mut` lend the read-only `Volume`.
- `FormatPlan` lays out an empty volume of any size and sector size, and picks the type and the
  cluster size from the volume's size when the caller leaves them open. `VolumeLayout` lays out a
  FAT32 Extensible Firmware Interface (EFI) system partition that holds one boot file.
- A cluster number is a `Cluster` and every sector count and sector position is a `u64`, so
  neither passes where the other belongs. `Attributes` is a set with `|`, `&` and `!`.
- The `embedded-io-07` feature, off by default, implements the `embedded-io` 0.7 traits for the
  file reader and writer.
- Kani proves every parser of bytes read from a disk, with a falsification patch for each harness.
  The tests compare against an independent library, dosfstools, mtools and two images a macOS
  host wrote, and two cargo-fuzz targets run weekly.

## BUGS

- The template's lag check guards the CI pin, not this file; a change that matters to a user of
  the crate belongs in a release line here.
