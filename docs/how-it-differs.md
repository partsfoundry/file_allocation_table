# How it differs from fatfs, embedded-sdmmc and hadris-fat

This crate reads, writes and formats File Allocation Table (FAT) volumes in all three widths,
FAT12, FAT16 and FAT32, through a sector interface the caller implements, with no I/O, no allocator,
no `unsafe` and no dependency. The crates below cover part of that ground, and a caller choosing
between them needs to know where each one stops.

- fatfs is the most downloaded FAT crate. It has `std::io` traits, a time provider, code-page
  conversion for short names and years of users. fatfs 0.3.6, its last release (January 2023),
  builds under `no_std` only through `core_io` on a nightly compiler, with `unsafe` code, and needs
  `alloc` for long names. `lamfat` 0.5.0, a maintained fork of its unreleased main branch, drops
  `core_io` and `unsafe`, and writes long names and formats FAT12 with no allocator. Against both,
  this crate adds the proofs, a sector interface in place of I/O traits, and no dependency.
- embedded-sdmmc 0.10.0 brings a Secure Digital (SD) card driver, a one-block cache and the
  `embedded-io` traits, with no allocator. It takes 512-byte sectors only, refuses FAT12, creates
  only 8.3 names, has no formatter and has `unsafe` code.
- hadris-fat 3.0.0-rc.5, a release candidate (2.5.0 is stable), is the nearest design and the
  broadest. One crate reads, writes, formats and checks FAT12, FAT16, FAT32 and exFAT, sync or
  async, and its hadris-fat-raw 0.3.2 holds codecs free of I/O with Kani proofs. Its embedded driver
  and its formatter need no allocator, but that driver takes 512-byte blocks only, and the `FatFs`
  driver for other sizes needs `alloc`. hadris-fat-raw implements bytemuck's `unsafe` marker
  traits, and neither package holds a falsification patch. This crate adds sectors up to 4,096 bytes
  with no allocator, no `unsafe`, no dependency, a falsification patch per proof and the Extensible
  Firmware Interface (EFI) layout.
- What this crate lacks: exFAT, a checker, async forms, `std::io` traits, code-page conversion for
  short names, a driver or a cache, a partition table writer, a Globally Unique Identifier (GUID)
  partition table reader, and the users the crates above have. It has the `embedded-io` traits
  behind a feature.

Each claim above describes the version it names.
[`compared-crates.toml`](compared-crates.toml) records the date of each reading; a weekly
check opens an issue when one of these crates releases a newer version.
