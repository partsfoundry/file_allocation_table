# Stranger run, 2026-11-29

The third run of this repository's stranger test, on version 0.1.0-pre.4 of this File Allocation
Table (FAT) crate, after the interface changes of #62 and #69. This page records what the stranger
did and what it found. A separate pull request makes the README fixes it calls for, and this
record holds none of them.

## How it was run

- A fresh agent session, model Opus. Its instructions said that any project-instruction or memory
  text in its context concerned other projects and that it should ignore that text.
- Its working directory held one entry, a fresh clone of `main` from GitHub at `7dd0ffb`, the
  commit of tag `v0.1.0-pre.4`. Its instructions confined it to that directory and forbade reading
  anything outside it.
- The operator withheld the answer key by deleting `docs/stranger-test.md` and both earlier run
  records, and committing the deletion in the clone.
- Its guides were the README and the rustdoc (from `cargo doc`), and it had to report as a finding
  every other file it read. It opened none, and listed three directories by name.
- Task text, in short, the same as the second run's: get the crate building and its tests and
  proofs passing from the README; then, in a separate crate with a path dependency on the clone,
  write a program that formats an in-memory volume, writes files and directories, reads them back
  and tries what the docs suggest, the `embedded-io` feature included; check its images with
  `fsck.fat -n`; then write up what the crate is. The task asked it to say whenever it guessed
  and to write down every question it would have asked a person.
- Every cargo command ran under a 12 GiB memory cap. The session ran for about 28 minutes, most of
  it the proof run.

## Result

| Measure | Outcome |
|---|---|
| Build | passed, `cargo build`, no warnings |
| Tests | passed: 299 unit tests, 67 integration tests (1 ignored, the host driver test), 18 doctests (1 ignored, the README's `embedded-io` example, which is `rust,ignore`), 26 seconds |
| Tests with the feature | passed, `cargo test --features embedded-io-07`: 305 unit, 74 integration (1 ignored), 18 doctests (1 ignored); `--all-features` the same |
| Ignored test | `cargo test -- --ignored` passed its one test on Linux, although the README places it on macOS |
| Documentation | `cargo doc --no-deps`, with and without the feature, passed, no warnings |
| Proofs | passed: `cargo kani`, 35 of 35 harnesses, 1,278 seconds of verification in 22.6 minutes, 4.7 gigabytes of peak memory; the slowest took 360, 166 and 120 seconds |
| A falsification record | one patch, applied as the README says, made its harness fail; reverted |
| Minimum Rust version | builds on 1.88 with the feature; 1.87 refuses with "requires rustc 1.88" |
| Fuzzing | `cargo +nightly fuzz run file_allocation_table_boot_sector` for 30 seconds, 2.43 million runs, no crash; the run rewrote `fuzz/Cargo.lock` |
| Its own program | compiled and ran on FAT12, FAT16 (512- and 4096-byte sectors) and FAT32: nested directories with long names, colliding numbered aliases and a non-ASCII name, 300,001 bytes written in pieces and read back, an overwrite, `set_len` shorter and longer, every refusal it tried, rename and move, removal, attributes, label, times, a full root and a full volume, the clean bit and the FAT32 hints, the `embedded-io` traits, an Extensible Firmware Interface (EFI) system partition through `VolumeLayout`, a partition it built by hand, a 512-byte buffer, and the footprint sizes |
| Onto `mkfs.fat` images | FAT12, FAT16 and FAT32 written cleanly; a small FAT32 refused with `LayoutContradictsClusterCount`, then written with `with_small_fat32(true)` |
| `fsck.fat -n` on its images | clean on all eleven volume images it closed with `mark_clean`; one it dropped without it showed the dirty bit and the stale FAT32 free-cluster hint, as the docs say |
| Files read beyond README and rustdoc | none opened; `examples/`, `tests/` and `falsifications/` listed by name |
| Installed by the stranger | nothing: Kani 0.68.0 with C Bounded Model Checker (CBMC) 6.11.0, cargo-fuzz 0.13.2 and dosfstools 4.2 were already present, mtools and `fsck_msdos` absent, so the run again did not test the Kani install path |

Kani printed the same two warnings as the earlier runs and still reported success: `use of an
unstable feature` (`#![feature(register_tool)]`), and `Found the following unsupported
constructs: caller_location (1), foreign function (1)`.

## Verdict

The test passes, with fixes owed. By [the cadence page](stranger-test.md), a run measures whether
a stranger with the README alone reaches a build and the proofs, and its findings are against the
README. This stranger reached a passing build, tests, documentation and all 35 proofs without
opening a file beyond the README and the rustdoc, and its own program worked. The two false claims
below are README text, not the interface, and the separate pull request fixes them with the rest.

## Questions, from its write-up

1. Is this crate published on crates.io, and if not, how should I depend on it? The README's
   `version = "0.1"` does not match 0.1.0-pre.4.
2. How big must a `VolumeLayout` partition be? The README does not say, and the crate refuses 64 MiB
   with `NotFat32`.
3. How do I run `cargo run --example image` from a scratch directory? From outside the crate,
   cargo cannot find `Cargo.toml`.
4. Does `cargo test --features embedded-io-07` run the README's `embedded-io` example as a
   doctest? Rustdoc still reports it as ignored.
5. What does the ignored host-driver test do on Linux? The README says it is for macOS, but it
   passed here.
6. Are the Kani warnings about `caller_location` and a foreign function expected, and which code
   reaches them?
7. How do I install cargo-fuzz, and should someone update `fuzz/Cargo.lock`? Running fuzz rewrites
   it.
8. Is there a way to write a Master Boot Record (MBR), or only to read one?

## Findings

The separate pull request carries a fix for each.

| Finding | Kind |
|---|---|
| `file_allocation_table = { version = "0.1", features = ["embedded-io-07"] }` does not resolve: the manifest version is `0.1.0-pre.4`, which `^0.1` does not match, and the crate is not on crates.io. | false claim |
| "The whole run takes 10 to 20 minutes": this run took 22.6 minutes. | false claim |
| `VolumeLayout` needs about 256 MiB (65,525 clusters of 4 KiB); the README gives no lower bound, and only the rustdoc names `MINIMUM_FAT32_CLUSTERS`. | omission |
| "Run them from a scratch directory" assumes `cargo run --example image` works outside the crate; it needs `--manifest-path`. | assumption |
| `examples/memory.rs` runs the first example; only the rustdoc names it. | omission |
| "On macOS" for the ignored driver test; it ran and passed on Linux. | apparent contradiction |
| "`cargo test --features embedded-io-07` runs this example": the doctest stays ignored with the feature on, and a test elsewhere runs a copy (a guess from a test's name). | apparent contradiction |
| The README's `embedded-io` example relies on `Memory` from the first example, so it is not self-contained. | omission |
| The Kani warnings are not mentioned. | omission |
| The README gives no way to install cargo-fuzz, and `fuzz/Cargo.lock` is stale, so a fuzz run rewrites it. | omission |
| There is no MBR writer, and the README does not say so; the stranger built a partition table by hand. | omission |
| "The crates.io package leaves out `fuzz/`" and "docs.rs builds with the feature on" assume a publication the stranger could not check. | assumption |

It checked these claims and found them true: the minimum Rust version, no dependency without the
feature, 35 harnesses at about 5 gigabytes, Kani 0.68.0, a falsification patch failing its
harness, `cargo test` well under a minute, `--nocapture` naming the skipped tools, the default
type and cluster table at 8, 64 and 600 MiB, sector sizes to 4,096 bytes, the `README.TXT` alias
with its kept long name, numbered aliases, `NameRefused` on a trailing dot or space, `lookup`
ignoring case, the `embedded-io` seek behaviour, `TimeOutOfRange` before any write,
`EntryChanged`, `DirectoryFull` on a fixed root, `mark_clean` and the dirty bit, the small FAT32
refusal, writes onto `mkfs.fat` volumes, every footprint size, and the `Offset` pattern.

## Confident wrong answers

It laid out a 64 MiB EFI system partition, because the README calls `VolumeLayout` "the one shape
a bootloader needs" and gives no lower bound; it failed with `NotFat32`, and it moved to 300 MiB.
It ran `cargo run --example image` from a scratch directory, as the README says, and cargo could
not find `Cargo.toml`.

## What the stranger said the crate is

A `no_std` library for FAT12, FAT16 and FAT32 volumes that allocates nothing and does no input or
output itself: a caller implements a small trait that reads and writes whole sectors. It reads the
boot sector, long names, paths and a Master Boot Record partition table (read only). A separate
`WritableVolume`, which needs an explicit UTC clock, creates, writes, resizes, renames and removes
files and directories and sets attributes and the label, ordering its writes so a crash leaks space
but never shares it, except during a rename. It formats any size with Windows-like defaults, and
lays out a FAT32 EFI system partition with one boot file without a device. Kani proofs, each with a
patch that breaks it, cover the parsing and the core write steps; tests compare it against
rust-fatfs, `fsck.fat` and `mkfs.fat`; and a feature adds the `embedded-io` 0.7 traits.
