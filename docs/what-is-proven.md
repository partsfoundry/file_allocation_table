# What is proven

Kani, a model checker, proves the properties this crate claims about File Allocation Table (FAT)
volumes, over every input each harness can unroll. Each proof ships with a falsification patch that
breaks the code and makes the proof fail, and this page carries each property, the setup Kani needs
and the tests the proofs stand beside.

`cargo build` builds the crate and `cargo test` runs its unit tests, integration tests and
documentation tests in well under a minute. The proofs need Kani, which `rustup` does not install.
Run `cargo install --locked kani-verifier --version 0.68.0`, then `cargo kani setup`. The setup
step downloads a model checker, so it needs network access. CI uses version 0.68.0, and another
version may verify differently. `cargo kani setup` also installs the nightly toolchain that Kani
pins. After that, `cargo kani` from the crate's directory runs every harness, one at a time. The
whole run takes 15 to 30 minutes and needs about 5 gigabytes of memory. Kani warns of two
unsupported constructs, `caller_location` and a foreign function. A harness fails if it can reach
either, so a passing run shows it cannot. `cargo kani --harness <name>` runs one. The README states
how many harnesses there are, and a test fails when its figure and the source differ.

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

The tests compare against rust-fatfs (the `lamfat` dev-dependency), `fsck -n`, dosfstools and
mtools: each writes trees that the others must read back, name for name and byte for byte. A host
without a tool skips its comparisons, and `FILE_ALLOCATION_TABLE_REQUIRE_TOOLS=1` makes each skip a
failure. CI runs every comparison on each pull request, and a weekly job runs 1000 generated trees.
[`comparison-tests.md`](comparison-tests.md) lists the tools, the generated trees and what runs
where.

The crate reads two FAT32 images that a macOS host formatted and wrote, to their recorded hashes. An
ignored test, `cargo test -- --ignored`, writes an Extensible Firmware Interface (EFI) image. On
macOS, `fsck_msdos` checks it and `hdiutil` attaches it to read it back; elsewhere it only writes it.

Two cargo-fuzz targets in the repository's `fuzz/` directory, which the crates.io package leaves
out, reach what the proofs bound. `file_allocation_table_boot_sector` reads an arbitrary volume at
each sector size and walks its directories, chains and files. `file_allocation_table_writer` runs
arbitrary writes, renames and removals on a hostile image or on a volume the crate formatted. Run
one with `cargo +nightly fuzz run <target>`; the weekly fuzz job runs both for a bounded time.
