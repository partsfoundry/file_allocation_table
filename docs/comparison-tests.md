# Tests against other implementations

The tests compare against rust-fatfs (the `lamfat` dev-dependency), an independent File Allocation Table (FAT) library.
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
