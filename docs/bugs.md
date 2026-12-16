# BUGS

The crate has no journal, because File Allocation Table (FAT) has none. A caller trusting it
with a volume should know what a crash can leave behind, how many writes a cluster costs, what
the clock must supply, and the measured cost of filling a directory.

- Not crash-atomic, and there is no journal, since FAT has none. The crate orders its writes so a
  crash leaks a cluster and never shares one, with one exception. A rename writes the new entry
  before it frees the old one, so a crash between the two leaves two entries naming one chain.
  `fsck.fat` reports that as shared clusters. The other order would lose the file on the same
  crash. A directory grows by a cluster the crate zeroes before it links it, so a crash never shows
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
- An entry keeps a copy of its directory slot from the moment the crate reads it, and a write does
  not update it, so look the entry up again after a write. Opening a reader or a writer, a rename,
  a removal or an attribute change through a stale entry refuses with `EntryChanged`.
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
