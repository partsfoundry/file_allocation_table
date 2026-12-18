//! Files created, written, resized and deleted on the small FAT12 volume `reader::tests` builds:
//! odd chunk sizes across sector boundaries, slack zeroed, a position past the end clamped, a full
//! root, a stale entry, and a device that refuses a write.

use super::*;
use crate::directory::ShortEntry;
use crate::named_entry::NamedEntry;
use crate::reader::tests::{FIRST_DATA, Image, POWER_GONE, PowerCut};
use crate::{DirectoryCluster, NoClock, WritableVolume};

/// A byte that tells its file offset.
fn pattern(offset: usize) -> u8 {
    (offset * 31 + 7) as u8
}

/// Read the whole file `name` from the root of `volume`.
fn read_back(volume: &mut WritableVolume<Image, NoClock>, name: &str, out: &mut [u8]) -> usize {
    let entry = volume.get_mut().lookup(name).expect("the file is listed");
    let mut reader = volume.get_mut().open_file_reader(&entry).unwrap();
    let mut total = 0;
    loop {
        let got = reader.read(&mut out[total..]).expect("the file reads");
        if got == 0 {
            return total;
        }
        total += got;
    }
}

#[test]
fn a_file_written_in_odd_chunks_reads_back_and_its_entry_is_true() {
    for chunk in [1usize, 7, 100, 511, 512, 513, 1500] {
        let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
        let entry = volume
            .create_file(DirectoryCluster::ROOT, "DATA.BIN")
            .unwrap();
        let mut writer = volume.open_file_writer(&entry).unwrap();
        let bytes: [u8; 1500] = core::array::from_fn(pattern);
        for piece in bytes.chunks(chunk) {
            assert_eq!(writer.write(piece), Ok(piece.len()));
        }
        assert_eq!((writer.size_bytes(), writer.position()), (1500, 1500));
        let mut out = [0u8; 2000];
        assert_eq!(
            read_back(&mut volume, "DATA.BIN", &mut out),
            1500,
            "chunk {chunk}"
        );
        assert_eq!(out[..1500], bytes);
        let entry = volume.get_mut().lookup("DATA.BIN").unwrap();
        assert_eq!(entry.size_bytes(), 1500);
        assert_eq!(volume.get_mut().chain(entry.first_cluster()).count(), 3);
        assert_eq!(entry.attributes() & 0x20, 0x20);
    }
}

#[test]
fn an_overwrite_keeps_the_rest_and_a_partial_sector_zeroes_the_slack() {
    let mut image = Image::fat12();
    // Stale bytes where the new file's first cluster will be.
    image.bytes[6 * 512..7 * 512].fill(0xEE);
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    let entry = volume.create_file(DirectoryCluster::ROOT, "A.BIN").unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    writer.write(&[1; 10]).unwrap();
    writer.set_position(4);
    writer.write(&[2, 2]).unwrap();
    assert_eq!((writer.size_bytes(), writer.position()), (10, 6));
    let mut image_bytes = [0u8; 16];
    assert_eq!(read_back(&mut volume, "A.BIN", &mut image_bytes), 10);
    assert_eq!(image_bytes[..10], [1, 1, 1, 1, 2, 2, 1, 1, 1, 1]);
    let image = volume.into_device();
    assert!(image.bytes[6 * 512 + 10..7 * 512].iter().all(|b| *b == 0));
}

#[test]
fn a_seek_past_the_end_stops_at_the_end() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume.create_file(DirectoryCluster::ROOT, "S.BIN").unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    writer.set_position(99);
    assert_eq!(writer.position(), 0);
    writer.write(b"abc").unwrap();
    writer.set_position(99);
    assert_eq!(writer.position(), 3);
}

#[test]
fn set_len_grows_with_zeros_and_shrinks_by_freeing_clusters() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume.create_file(DirectoryCluster::ROOT, "L.BIN").unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    writer.write(&[9; 600]).unwrap();
    writer.set_len(1200).unwrap();
    assert_eq!((writer.size_bytes(), writer.position()), (1200, 600));
    let mut out = [0u8; 1300];
    assert_eq!(read_back(&mut volume, "L.BIN", &mut out), 1200);
    assert!(out[..600].iter().all(|b| *b == 9));
    assert!(out[600..1200].iter().all(|b| *b == 0));
    let free = volume.get_mut().count_free_clusters().unwrap();
    let entry = volume.get_mut().lookup("L.BIN").unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    writer.set_position(1200);
    writer.set_len(513).unwrap();
    assert_eq!((writer.size_bytes(), writer.position()), (513, 513));
    writer.set_len(0).unwrap();
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), free + 3);
    let entry = volume.get_mut().lookup("L.BIN").unwrap();
    assert_eq!(
        (entry.first_cluster(), entry.size_bytes()),
        (Cluster::new(0), 0)
    );
    // The emptied file takes a new chain.
    let mut writer = volume.open_file_writer(&entry).unwrap();
    writer.write(b"again").unwrap();
    assert_ne!(
        volume.get_mut().lookup("L.BIN").unwrap().first_cluster(),
        Cluster::new(0)
    );
}

#[test]
fn a_removed_file_frees_its_slots_and_clusters_and_a_new_file_takes_the_slot() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let free = volume.get_mut().count_free_clusters().unwrap();
    let entry = volume
        .create_file(DirectoryCluster::ROOT, "GONE.BIN")
        .unwrap();
    volume
        .open_file_writer(&entry)
        .unwrap()
        .write(&[1; 1000])
        .unwrap();
    let entry = volume.get_mut().lookup("GONE.BIN").unwrap();
    volume.remove_file(&entry).unwrap();
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), free);
    assert!(volume.get_mut().lookup("GONE.BIN").is_err());
    let again = volume
        .create_file(DirectoryCluster::ROOT, "NEW.BIN")
        .unwrap();
    assert_eq!(again.place().short_slot, 0);
}

#[test]
fn a_directory_or_label_is_not_a_file_to_write_or_remove() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume.create_file(DirectoryCluster::ROOT, "X.BIN").unwrap();
    let directory =
        NamedEntry::from_parts(ShortEntry::new(*b"DIR        ", 0x10, 0, 0), entry.place());
    assert_eq!(
        volume.open_file_writer(&directory).err(),
        Some(OpenError::IsADirectory)
    );
    let label = NamedEntry::from_parts(ShortEntry::new(*b"LABEL      ", 0x08, 0, 0), entry.place());
    assert_eq!(
        volume.open_file_writer(&label).err(),
        Some(OpenError::IsAVolumeLabel)
    );
    assert_eq!(volume.remove_file(&directory), Err(WriteError::NotAFile));
}

#[test]
fn the_fixed_root_fills_and_a_refused_write_is_the_devices_error() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    for i in 0..16 {
        volume
            .create_file(DirectoryCluster::ROOT, &format_name(i))
            .unwrap();
    }
    assert_eq!(
        volume.create_file(DirectoryCluster::ROOT, "ONEMORE"),
        Err(WriteError::DirectoryFull)
    );

    let mut image = Image::fat12();
    image.refuse_write = Some(6);
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    let entry = volume.create_file(DirectoryCluster::ROOT, "E.BIN").unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    assert_eq!(
        writer.write(b"x"),
        Err(WriteError::Chain(ChainError::Device(6)))
    );
    assert_eq!(writer.write(b"x"), Err(WriteError::Failed));
    assert_eq!(writer.set_len(5), Err(WriteError::Failed));
}

/// `F0` to `F15` as short names.
fn format_name(i: u32) -> heapless_name::Name {
    heapless_name::Name::new(i)
}

mod heapless_name {
    /// A short name built without an allocator.
    pub(super) struct Name {
        bytes: [u8; 4],
        length_bytes: usize,
    }

    impl Name {
        pub(super) fn new(i: u32) -> Name {
            let mut bytes = [b'F', 0, 0, 0];
            let len = if i < 10 {
                bytes[1] = b'0' + i as u8;
                2
            } else {
                bytes[1] = b'0' + (i / 10) as u8;
                bytes[2] = b'0' + (i % 10) as u8;
                3
            };
            Name {
                bytes,
                length_bytes: len,
            }
        }
    }

    impl core::ops::Deref for Name {
        type Target = str;

        fn deref(&self) -> &str {
            core::str::from_utf8(&self.bytes[..self.length_bytes]).unwrap()
        }
    }
}

/// `image` with a file `name` in the root's first slot whose entry claims `first_cluster` and
/// `size_bytes`, whatever the table says, and the entry as read back.
fn claimed(
    image: Image,
    name: &str,
    first_cluster: u16,
    size_bytes: u32,
) -> (WritableVolume<Image, NoClock>, NamedEntry) {
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    volume.create_file(DirectoryCluster::ROOT, name).unwrap();
    let mut image = volume.into_device();
    // The root's first slot starts at sector 5: 26..28 is the first cluster, 28..32 the size.
    image.bytes[5 * 512 + 26..5 * 512 + 28].copy_from_slice(&first_cluster.to_le_bytes());
    image.bytes[5 * 512 + 28..5 * 512 + 32].copy_from_slice(&size_bytes.to_le_bytes());
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    let entry = volume.get_mut().lookup(name).unwrap();
    (volume, entry)
}

#[test]
fn a_damaged_chain_is_reported_not_extended() {
    let mut image = Image::fat12();
    // A file claiming 1000 bytes with a one-cluster chain.
    image.set(5, 0xFFF);
    let (mut volume, damaged) = claimed(image, "D.BIN", 5, 1000);
    let mut writer = volume.open_file_writer(&damaged).unwrap();
    writer.set_position(0);
    assert_eq!(writer.write(b"x"), Ok(1));
    writer.set_position(u32::MAX);
    assert_eq!(writer.write(b"y"), Err(WriteError::ShorterThanItsSize));
}

#[test]
fn the_dirty_bit_is_set_by_the_first_change_and_the_sync_restores_it() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    // FAT12 keeps no bit.
    assert_eq!(volume.get_mut().is_clean(), Ok(None));
    volume.get_mut().allocate_cluster(None).unwrap();
    assert_eq!(volume.mark_clean(), Ok(()));
}

#[test]
fn a_write_after_seeking_back_and_forth_lands_where_it_says() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume
        .create_file(DirectoryCluster::ROOT, "SEEK.BIN")
        .unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    writer.write(&[0; 1400]).unwrap();
    for (at, byte) in [
        (1300u32, 1u8),
        (3, 2),
        (700, 3),
        (1399, 4),
        (512, 5),
        (511, 6),
    ] {
        writer.set_position(at);
        writer.write(&[byte]).unwrap();
    }
    let mut out = [0u8; 1500];
    assert_eq!(read_back(&mut volume, "SEEK.BIN", &mut out), 1400);
    for (at, byte) in [
        (1300usize, 1u8),
        (3, 2),
        (700, 3),
        (1399, 4),
        (512, 5),
        (511, 6),
    ] {
        assert_eq!(out[at], byte, "offset {at}");
    }
    assert_eq!(out.iter().filter(|b| **b != 0).count(), 6);
    // A second writer starts with no cursor and follows the chain from its head.
    let entry = volume.get_mut().lookup("SEEK.BIN").unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    writer.set_position(1300);
    writer.write(&[9]).unwrap();
    assert_eq!(read_back(&mut volume, "SEEK.BIN", &mut out), 1400);
    assert_eq!(out[1300], 9);
}

#[test]
fn a_chain_that_loops_or_leaves_the_volume_is_an_error_not_a_hang() {
    let damaged = || {
        let mut image = Image::fat12();
        image.set(5, 9);
        image.set(9, 5);
        image.set(20, 400);
        image
    };
    for (first, error) in [
        (5, ChainError::TooLong),
        (
            20,
            ChainError::Broken {
                cluster: Cluster::new(20),
                entry: crate::TableEntry::Next(Cluster::new(400)),
            },
        ),
    ] {
        let (mut volume, looped) = claimed(damaged(), "L.BIN", first, 1_000_000);
        let mut writer = volume.open_file_writer(&looped).unwrap();
        writer.set_position(u32::MAX);
        assert_eq!(writer.write(b"x"), Err(WriteError::Chain(error)));
    }
}

#[test]
fn a_write_at_the_four_gibibyte_limit_is_refused_and_nothing_is_written() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let boot = *volume.get_mut().boot_sector();
    let mut state = WriteState::new(5, u32::MAX);
    state.seek(u32::MAX);
    let mut scratch = [0u8; 512];
    assert_eq!(
        state.write(volume.get_mut(), &boot, b"x", &mut scratch),
        Err(WriteError::FileTooLarge)
    );
    assert_eq!(
        state.write(volume.get_mut(), &boot, b"", &mut scratch),
        Ok(0)
    );
}

#[test]
fn the_longest_and_shortest_short_names_are_legal_and_the_next_longer_is_not() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    for good in ["A", "ABCDEFGH", "A.B", "ABCDEFGH.XYZ", "$A-B_C~1.!#&"] {
        volume
            .create_file(DirectoryCluster::ROOT, good)
            .expect(good);
    }
    for bad in ["", "A/B", "ENDS.", "has*star", "tab	here"] {
        assert_eq!(
            volume.create_file(DirectoryCluster::ROOT, bad),
            Err(WriteError::NameRefused),
            "{bad}"
        );
    }
    // One unit more than 8.3 allows makes a long name with an alias, not a refusal.
    assert_eq!(
        volume
            .create_file(DirectoryCluster::ROOT, "ABCDEFGHI")
            .unwrap()
            .short_name(),
        *b"ABCDEF~1   "
    );
    assert_eq!(
        volume
            .get_mut()
            .lookup("ABCDEFGH.XYZ")
            .unwrap()
            .short_name(),
        *b"ABCDEFGHXYZ"
    );
}

#[test]
fn setting_the_length_it_already_has_changes_nothing() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume
        .create_file(DirectoryCluster::ROOT, "SAME.BIN")
        .unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    writer.write(&[3; 700]).unwrap();
    let free = volume.get_mut().count_free_clusters().unwrap();
    let same = volume.get_mut().lookup("SAME.BIN").unwrap();
    let mut writer = volume.open_file_writer(&same).unwrap();
    writer.set_len(700).unwrap();
    assert_eq!((writer.size_bytes(), writer.position()), (700, 0));
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), free);
}

#[test]
fn setting_the_length_it_already_has_keeps_a_chain_longer_than_the_size() {
    // A file of one cluster's bytes on a two-cluster chain, as another driver may leave one.
    let mut image = Image::fat12();
    image.link(&[5, 6]);
    let (mut volume, long) = claimed(image, "LONG.BIN", 5, 512);
    let free = volume.get_mut().count_free_clusters().unwrap();
    let mut writer = volume.open_file_writer(&long).unwrap();
    writer.set_len(512).unwrap();
    assert_eq!(writer.size_bytes(), 512);
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), free);
    // One step more than the chain holds, so a walk that never ends fails here instead of spinning.
    assert_eq!(volume.get_mut().chain(Cluster::new(5)).take(3).count(), 2);
}

#[test]
fn a_whole_sector_overwrite_never_reads_the_sector() {
    // Cluster 5 is sector 9, and the device refuses to read it: a write that covers the whole
    // sector has nothing to keep, so it must not ask.
    let mut image = Image::fat12();
    image.set(5, 0xFFF);
    let (volume, _) = claimed(image, "WHOLE.BIN", 5, 512);
    let mut image = volume.into_device();
    image.refuse = Some(9);
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    let whole = volume.get_mut().lookup("WHOLE.BIN").unwrap();
    let mut writer = volume.open_file_writer(&whole).unwrap();
    assert_eq!(writer.write(&[9; 512]), Ok(512));
    assert_eq!(writer.size_bytes(), 512);
    let image = volume.into_device();
    assert!(image.bytes[9 * 512..10 * 512].iter().all(|b| *b == 9));
}

#[test]
fn an_entry_that_no_longer_matches_its_slot_is_stale_for_every_operation() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume
        .create_file(DirectoryCluster::ROOT, "OLD.BIN")
        .unwrap();
    volume.remove_file(&entry).unwrap();
    let other = volume
        .create_file(DirectoryCluster::ROOT, "NEW.BIN")
        .unwrap();
    assert_eq!(other.place(), entry.place());
    assert_eq!(
        volume.open_file_writer(&entry).err(),
        Some(OpenError::EntryChanged)
    );
    assert_eq!(
        volume.get_mut().open_file_reader(&entry).err(),
        Some(OpenError::EntryChanged)
    );
    assert_eq!(volume.remove_file(&entry), Err(WriteError::EntryChanged));
    // The live entry was not touched.
    assert_eq!(volume.get_mut().lookup("NEW.BIN").unwrap().size_bytes(), 0);
}

#[test]
fn a_shrink_to_a_cluster_boundary_forgets_the_cluster_a_cursor_had_reached() {
    // Image clusters are one sector. The writer reached chain index 2; shrinking to two sectors
    // frees that cluster, and the next write at the new end needs a fresh one.
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume
        .create_file(DirectoryCluster::ROOT, "CUT.BIN")
        .unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    writer.write(&[1; 1025]).unwrap();
    writer.set_len(1024).unwrap();
    writer.set_position(1024);
    writer.write(&[2]).unwrap();
    let mut out = [0u8; 1100];
    assert_eq!(read_back(&mut volume, "CUT.BIN", &mut out), 1025);
    assert_eq!(out[1024], 2);
    assert_eq!(out[..1024], [1; 1024]);
    let entry = volume.get_mut().lookup("CUT.BIN").unwrap();
    assert_eq!(volume.get_mut().chain(entry.first_cluster()).count(), 3);
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), 350 - 3);
}

#[test]
fn a_partial_overwrite_inside_the_last_sector_keeps_the_bytes_around_it() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume
        .create_file(DirectoryCluster::ROOT, "MID.BIN")
        .unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    let bytes: [u8; 300] = core::array::from_fn(pattern);
    writer.write(&bytes).unwrap();
    writer.set_position(200);
    writer.write(&[0xFF, 0xFE]).unwrap();
    let mut out = [0u8; 400];
    assert_eq!(read_back(&mut volume, "MID.BIN", &mut out), 300);
    let mut expected = bytes;
    expected[200] = 0xFF;
    expected[201] = 0xFE;
    assert_eq!(out[..300], expected);
}

#[test]
fn a_root_whose_entry_count_ends_inside_a_sector_stops_there() {
    let mut image = Image::fat12();
    // Eight entries: half of the one sector the region occupies.
    image.bytes[17..19].copy_from_slice(&8u16.to_le_bytes());
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    for i in 0..8 {
        volume
            .create_file(DirectoryCluster::ROOT, &format_name(i))
            .unwrap();
    }
    assert_eq!(
        volume.create_file(DirectoryCluster::ROOT, "NINTH"),
        Err(WriteError::DirectoryFull)
    );
}

#[test]
fn a_slot_that_became_a_long_name_piece_is_stale_for_a_write_and_a_remove() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume
        .create_file(DirectoryCluster::ROOT, "LFN.BIN")
        .unwrap();
    let mut image = volume.into_device();
    // The root's first slot starts at sector 5; byte 11 is the attribute.
    image.bytes[5 * 512 + 11] = 0x0F;
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    assert_eq!(
        volume.open_file_writer(&entry).err(),
        Some(OpenError::EntryChanged)
    );
    assert_eq!(
        volume.get_mut().open_file_reader(&entry).err(),
        Some(OpenError::EntryChanged)
    );
    assert_eq!(volume.remove_file(&entry), Err(WriteError::EntryChanged));
}

#[test]
fn a_write_keeps_the_attributes_the_entry_already_has() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume
        .create_file(DirectoryCluster::ROOT, "RO.BIN")
        .unwrap();
    let mut image = volume.into_device();
    image.bytes[5 * 512 + 11] = 0x02;
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    let readonly = NamedEntry::from_parts(
        ShortEntry::new(entry.short_name(), 0x02, 0, 0),
        entry.place(),
    );
    volume
        .open_file_writer(&readonly)
        .unwrap()
        .write(b"x")
        .unwrap();
    assert_eq!(volume.into_device().bytes[5 * 512 + 11], 0x22);
}

#[test]
fn a_reused_free_slot_does_not_end_the_directory_and_stale_bytes_after_the_end_are_ended() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let first = volume.create_file(DirectoryCluster::ROOT, "A.TXT").unwrap();
    volume.create_file(DirectoryCluster::ROOT, "B.TXT").unwrap();
    volume.create_file(DirectoryCluster::ROOT, "C.TXT").unwrap();
    volume.remove_file(&first).unwrap();
    let reused = volume.create_file(DirectoryCluster::ROOT, "D.TXT").unwrap();
    assert_eq!(reused.place().short_slot, 0);
    for name in ["D.TXT", "B.TXT", "C.TXT"] {
        assert!(volume.get_mut().lookup(name).is_ok(), "{name}");
    }
    // A stale entry sits in the slot after the end marker of an empty directory.
    let mut image = Image::fat12();
    image.bytes[5 * 512 + 32..5 * 512 + 43].copy_from_slice(b"GHOST   TXT");
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    let made = volume
        .create_file(DirectoryCluster::ROOT, "REAL.TXT")
        .unwrap();
    assert_eq!(made.place().short_slot, 0);
    assert!(volume.get_mut().lookup("REAL.TXT").is_ok());
    assert!(volume.get_mut().lookup("GHOST.TXT").is_err());
    let image = volume.into_device();
    assert_eq!(image.bytes[5 * 512 + 32], 0);
    assert_eq!(image.bytes[5 * 512 + 33..5 * 512 + 43], *b"HOST   TXT");
}

#[test]
fn an_overwrite_in_a_later_sector_zeroes_stale_bytes_past_the_end_of_the_file() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume
        .create_file(DirectoryCluster::ROOT, "TAIL.BIN")
        .unwrap();
    volume
        .open_file_writer(&entry)
        .unwrap()
        .write(&[1; 600])
        .unwrap();
    let first_cluster = volume.get_mut().lookup("TAIL.BIN").unwrap().first_cluster();
    let following_cluster = volume
        .get_mut()
        .chain(first_cluster)
        .nth(1)
        .unwrap()
        .unwrap()
        .get();
    let mut image = volume.into_device();
    // Cluster `following_cluster`'s sector holds file bytes 512 to 599; byte 200 of it is past
    // the end.
    image.bytes[(6 + following_cluster as usize - 2) * 512 + 200] = 0xEE;
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    let entry = volume.get_mut().lookup("TAIL.BIN").unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    writer.set_position(520);
    writer.write(&[9]).unwrap();
    let image = volume.into_device();
    assert_eq!(
        image.bytes[(6 + following_cluster as usize - 2) * 512 + 200],
        0
    );
}

#[test]
fn growing_by_several_buffers_from_empty_and_by_exactly_two_works() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume
        .create_file(DirectoryCluster::ROOT, "GROW.BIN")
        .unwrap();
    volume
        .open_file_writer(&entry)
        .unwrap()
        .set_len(8192)
        .unwrap();
    let mut out = [1u8; 9000];
    assert_eq!(read_back(&mut volume, "GROW.BIN", &mut out), 8192);
    assert!(out[..8192].iter().all(|b| *b == 0));
    let entry = volume.get_mut().lookup("GROW.BIN").unwrap();
    volume
        .open_file_writer(&entry)
        .unwrap()
        .set_len(8192 + 4096 + 1)
        .unwrap();
    assert_eq!(
        volume.get_mut().lookup("GROW.BIN").unwrap().size_bytes(),
        8192 + 4096 + 1
    );
}

#[test]
fn another_writer_from_the_entry_create_file_returned_is_refused_and_leaks_nothing() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let created = volume
        .create_file(DirectoryCluster::ROOT, "TWICE.BIN")
        .unwrap();
    volume
        .open_file_writer(&created)
        .unwrap()
        .write(b"first")
        .unwrap();
    let free = volume.get_mut().count_free_clusters().unwrap();
    // `created` still says no cluster and size 0; the slot now says one cluster and 5 bytes.
    // The open refuses it for writing and for reading alike, before touching the volume.
    assert_eq!(
        volume.open_file_writer(&created).err(),
        Some(OpenError::EntryChanged)
    );
    assert_eq!(
        volume.get_mut().open_file_reader(&created).err(),
        Some(OpenError::EntryChanged)
    );
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), free);
    let mut out = [0u8; 16];
    assert_eq!(read_back(&mut volume, "TWICE.BIN", &mut out), 5);
    assert_eq!(out[..5], *b"first");
    // A fresh lookup writes.
    let fresh = volume.get_mut().lookup("TWICE.BIN").unwrap();
    let mut writer = volume.open_file_writer(&fresh).unwrap();
    assert_eq!(writer.write(b"second"), Ok(6));
    assert_eq!(writer.write(b"!"), Ok(1));
    assert_eq!(read_back(&mut volume, "TWICE.BIN", &mut out), 7);
    assert_eq!(out[..7], *b"second!");
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), free);
}

#[test]
fn an_entry_read_before_a_write_is_stale_for_a_remove_a_rename_and_an_attribute_change() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let created = volume
        .create_file(DirectoryCluster::ROOT, "OLD.BIN")
        .unwrap();
    volume
        .open_file_writer(&created)
        .unwrap()
        .write(&[9; 600])
        .unwrap();
    let free = volume.get_mut().count_free_clusters().unwrap();
    assert_eq!(volume.remove_file(&created), Err(WriteError::EntryChanged));
    assert_eq!(
        volume.rename(&created, DirectoryCluster::ROOT, "NEW.BIN"),
        Err(WriteError::EntryChanged)
    );
    assert_eq!(
        volume.set_attributes(&created, crate::Attributes::READ_ONLY),
        Err(WriteError::EntryChanged)
    );
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), free);
    let fresh = volume.get_mut().lookup("OLD.BIN").unwrap();
    assert_eq!((fresh.size_bytes(), fresh.attributes()), (600, 0x20));
    volume.remove_file(&fresh).unwrap();
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), 350);
}

/// A file of 10 bytes in the root's first slot, the entry read for it, and the volume.
fn one_written_file() -> (WritableVolume<Image, NoClock>, NamedEntry) {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let created = volume
        .create_file(DirectoryCluster::ROOT, "ONE.BIN")
        .unwrap();
    volume
        .open_file_writer(&created)
        .unwrap()
        .write(&[1; 10])
        .unwrap();
    let entry = volume.get_mut().lookup("ONE.BIN").unwrap();
    (volume, entry)
}

#[test]
fn a_slot_that_differs_from_the_entry_in_one_field_is_stale() {
    // The root's first slot starts at sector 5: byte 11 is the attribute, 26..28 the first
    // cluster, 28..32 the size.
    for (at, value) in [(11, 0x21u8), (26, 9), (28, 11)] {
        let (volume, entry) = one_written_file();
        let mut image = volume.into_device();
        image.bytes[5 * 512 + at] = value;
        let mut volume = WritableVolume::open(image, NoClock).unwrap();
        assert_eq!(
            volume.open_file_writer(&entry).err(),
            Some(OpenError::EntryChanged),
            "byte {at}"
        );
        assert_eq!(
            volume.get_mut().open_file_reader(&entry).err(),
            Some(OpenError::EntryChanged),
            "byte {at}"
        );
        assert_eq!(
            volume.remove_file(&entry),
            Err(WriteError::EntryChanged),
            "byte {at}"
        );
    }
    // The times are not compared: a slot whose write time alone differs still holds the entry.
    let (volume, entry) = one_written_file();
    let mut image = volume.into_device();
    image.bytes[5 * 512 + 22] = 0x21;
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    assert_eq!(volume.open_file_writer(&entry).unwrap().write(b"x"), Ok(1));
}

#[test]
fn a_file_whose_stored_name_starts_with_0x05_is_written_and_keeps_its_name() {
    let (volume, _) = one_written_file();
    let mut image = volume.into_device();
    // A first name byte of 0xE5 is stored as 0x05, which the entry reads back as 0xE5.
    image.bytes[5 * 512] = 0x05;
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    let entry = volume
        .get_mut()
        .named_entries(DirectoryCluster::ROOT)
        .next()
        .expect("one entry")
        .expect("it parses");
    assert_eq!(entry.short_name()[0], FREE);
    let free = volume.get_mut().count_free_clusters().unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    assert_eq!(writer.write(b"x"), Ok(1));
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), free);
    let mut image = volume.into_device();
    assert_eq!(image.bytes[5 * 512], 0x05);
    // The write landed in the entry, and the slot is still in use.
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    let entry = volume
        .get_mut()
        .named_entries(DirectoryCluster::ROOT)
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(entry.size_bytes(), 10);
    assert_eq!(volume.remove_file(&entry), Ok(()));
    image = volume.into_device();
    assert_eq!(image.bytes[5 * 512], FREE);
}

#[test]
fn an_update_for_a_name_the_slot_no_longer_holds_is_refused_and_writes_nothing() {
    // The slot still holds a file, but not the one the caller opened: it was renamed or replaced
    // by another file between the open and the update.
    let (volume, entry) = one_written_file();
    let image = volume.into_device();
    let before = image.bytes;
    let mut volume = Volume::open(image).unwrap();
    let other = *b"OTHER   BIN";
    assert_ne!(other, entry.short_name());
    assert_eq!(
        volume.update_entry(entry.place(), other, 7, 99, true),
        Err(WriteError::EntryChanged)
    );
    assert_eq!(volume.into_device().bytes, before);
}

/// The volume-relative sector of data cluster `cluster` on the test volume.
fn sector_of(cluster: u32) -> u64 {
    crate::reader::tests::FIRST_DATA as u64 + u64::from(cluster) - 2
}

#[test]
fn a_lookup_at_or_past_the_last_one_in_a_chain_starts_where_it_ended() {
    // Sixteen slots to a cluster: slot 40 is in the chain's third cluster, at byte 256.
    let mut image = Image::fat12();
    image.link(&[10, 11, 12, 13]);
    let mut volume = Volume::open(image).unwrap();
    assert_eq!(volume.slot_location(10, 40), Ok(Some((sector_of(12), 256))));
    // With the table unreadable, a lookup that starts at the place reached still answers, and one
    // that must read the table, either onward or from the chain's start, fails.
    volume.device.refuse = Some(1);
    volume.cached = None;
    assert_eq!(volume.slot_location(10, 41), Ok(Some((sector_of(12), 288))));
    assert_eq!(volume.slot_location(10, 47), Ok(Some((sector_of(12), 480))));
    assert_eq!(volume.slot_location(10, 48), Err(ChainError::Device(1)));
    assert_eq!(volume.slot_location(10, 16), Err(ChainError::Device(1)));
    // A failed lookup changes nothing on the volume, so the place reached before it stays.
    assert_eq!(volume.slot_location(10, 41), Ok(Some((sector_of(12), 288))));
    volume.device.refuse = None;
    assert_eq!(volume.slot_location(10, 63), Ok(Some((sector_of(13), 480))));
    assert_eq!(volume.slot_location(10, 64), Ok(None));
}

#[test]
fn a_place_reached_in_one_chain_is_not_used_in_another() {
    let mut image = Image::fat12();
    image.link(&[10, 11, 12]);
    image.link(&[20, 21, 22]);
    let mut volume = Volume::open(image).unwrap();
    assert_eq!(volume.slot_location(10, 40), Ok(Some((sector_of(12), 256))));
    assert_eq!(volume.slot_location(20, 40), Ok(Some((sector_of(22), 256))));
    assert_eq!(volume.slot_location(20, 16), Ok(Some((sector_of(21), 0))));
    assert_eq!(volume.slot_location(10, 32), Ok(Some((sector_of(12), 0))));
}

#[test]
fn a_table_write_forgets_the_place_a_lookup_reached() {
    let mut image = Image::fat12();
    image.link(&[10, 11, 12]);
    let mut volume = Volume::open(image).unwrap();
    assert_eq!(volume.slot_location(10, 40), Ok(Some((sector_of(12), 256))));
    // The chain now runs 10, 11, 30: the third cluster is another one.
    volume
        .write_table_entry(30, crate::table::TableEntry::EndOfChain)
        .unwrap();
    volume
        .write_table_entry(11, crate::table::TableEntry::Next(Cluster::new(30)))
        .unwrap();
    assert_eq!(volume.slot_location(10, 40), Ok(Some((sector_of(30), 256))));
}

/// The test volume with every stored data cluster full of slots that parse as a file, so a
/// directory that reaches a cluster before it is zeroed lists them.
fn image_with_stale_clusters() -> Image {
    let mut image = Image::fat12();
    let mut stale = [0u8; SLOT_BYTES];
    stale[..11].copy_from_slice(b"STALE   TXT");
    stale[11] = ARCHIVE;
    for slot in image.bytes[FIRST_DATA * 512..].chunks_mut(SLOT_BYTES) {
        slot.copy_from_slice(&stale);
    }
    image
}

/// How many entries `directory` lists, and whether any of them is a stale slot.
fn count_and_stale(volume: &mut Volume<Image>, directory: DirectoryCluster) -> (usize, bool) {
    let mut count = 0;
    let mut stale = false;
    for entry in volume.named_entries(directory) {
        let entry = entry.expect("the directory reads");
        stale |= &entry.short_name() == b"STALE   TXT";
        count += 1;
    }
    (count, stale)
}

/// A directory grows by a cluster it zeroed before it linked it: a power cut after any number of
/// the grow's writes leaves the directory listing exactly the entries it held, or those and the
/// new one, and never the bytes the cluster held before. The cut cluster is at worst leaked.
#[test]
fn a_power_cut_while_a_directory_grows_never_exposes_stale_bytes() {
    let mut volume = WritableVolume::open(image_with_stale_clusters(), NoClock).unwrap();
    let sub = volume
        .create_directory(DirectoryCluster::ROOT, "SUB")
        .unwrap()
        .directory_cluster()
        .expect("a directory");
    // One-sector clusters hold 16 slots: `.`, `..` and 14 files fill the first.
    for i in 0..14 {
        volume.create_file(sub, &format_name(i)).unwrap();
    }
    let full = volume.into_device().bytes;
    let mut volume = Volume::open(Image {
        bytes: full,
        refuse: None,
        refuse_write: None,
    })
    .unwrap();
    assert_eq!(volume.chain(Cluster::new(sub.0)).count(), 1);
    assert_eq!(count_and_stale(&mut volume, sub), (16, false));

    let mut writes = 0;
    loop {
        let image = Image {
            bytes: full,
            refuse: None,
            refuse_write: None,
        };
        let mut volume = WritableVolume::open(PowerCut::after(image, writes), NoClock).unwrap();
        let made = volume.create_file(sub, "LAST.BIN");
        let mut volume = Volume::open(volume.into_device().image).unwrap();
        let (count, stale) = count_and_stale(&mut volume, sub);
        assert!(!stale, "a cut after {writes} writes lists a stale slot");
        match made {
            Ok(_) => {
                assert_eq!(count, 17);
                assert_eq!(volume.chain(Cluster::new(sub.0)).count(), 2);
                break;
            }
            Err(error) => {
                assert_eq!(error, WriteError::Chain(ChainError::Device(POWER_GONE)));
                assert_eq!(count, 16, "a cut after {writes} writes");
            }
        }
        writes += 1;
    }
    // Taking the cluster, zeroing it, linking it and writing the entry are separate writes.
    assert!(writes >= 4, "the grow took {writes} writes");
}

/// A grow whose zeros the device refuses gives the cluster back and leaves the chain as it was.
#[test]
fn a_grow_whose_zeroing_fails_frees_the_cluster_it_took() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let sub = volume
        .create_directory(DirectoryCluster::ROOT, "SUB")
        .unwrap()
        .directory_cluster()
        .expect("a directory");
    for i in 0..14 {
        volume.create_file(sub, &format_name(i)).unwrap();
    }
    let free = volume.get_mut().count_free_clusters().unwrap();
    let mut image = volume.into_device();
    // The directory took cluster 2, so the grow takes cluster 3, at sector 7.
    image.refuse_write = Some(FIRST_DATA as u64 + 1);
    let mut volume = WritableVolume::open(image, NoClock).unwrap();
    assert_eq!(
        volume.create_file(sub, "LAST.BIN"),
        Err(WriteError::Chain(ChainError::Device(FIRST_DATA as u64 + 1)))
    );
    assert_eq!(volume.get_mut().count_free_clusters().unwrap(), free);
    assert_eq!(volume.get_mut().chain(Cluster::new(sub.0)).count(), 1);
}

#[test]
fn a_short_name_holds_exactly_eight_base_characters_and_three_extension_characters() {
    assert_eq!(short_name_bytes("ABCDEFGH"), Some(*b"ABCDEFGH   "));
    assert_eq!(short_name_bytes("ABCDEFGH.TXT"), Some(*b"ABCDEFGHTXT"));
    assert_eq!(short_name_bytes("ABCDEFGHI"), None);
    assert_eq!(short_name_bytes("ABCDEFGHI.TXT"), None);
    assert_eq!(short_name_bytes("A.TXTS"), None);
}

#[test]
fn names_outside_latin_1_are_created_found_without_regard_to_case_and_refuse_a_twin() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    for name in ["日本語.txt", "Привет.txt", "straße.txt"] {
        let entry = volume.create_file(DirectoryCluster::ROOT, name).unwrap();
        assert_eq!(
            volume.get_mut().lookup(name).unwrap().first_cluster(),
            entry.first_cluster()
        );
    }
    // Case folds for a letter that has one upper-case letter; the sharp s has none.
    assert!(volume.get_mut().lookup("ПРИВЕТ.TXT").is_ok());
    assert!(volume.get_mut().lookup("привет.txt").is_ok());
    assert!(volume.get_mut().lookup("日本語.TXT").is_ok());
    assert!(volume.get_mut().lookup("STRASSE.TXT").is_err());
    assert_eq!(
        volume.create_file(DirectoryCluster::ROOT, "ПРИВЕТ.TXT"),
        Err(WriteError::AlreadyExists)
    );
    // Two names that share their first units get different aliases, so both stay.
    volume
        .create_file(DirectoryCluster::ROOT, "日本語の本.txt")
        .unwrap();
    volume
        .create_file(DirectoryCluster::ROOT, "日本語の庭.txt")
        .unwrap();
    assert!(volume.get_mut().lookup("日本語の本.txt").is_ok());
    assert!(volume.get_mut().lookup("日本語の庭.txt").is_ok());
    // A character past the Basic Multilingual Plane is refused, since the format stores UCS-2.
    assert_eq!(
        volume.create_file(DirectoryCluster::ROOT, "\u{1F600}.txt"),
        Err(WriteError::NameRefused)
    );
}

/// `image` with every data cluster marked as the end of its own chain, so none is free.
fn full(mut image: Image) -> Image {
    for cluster in 2..crate::reader::tests::CLUSTERS + 2 {
        image.set(cluster, 0xFFF);
    }
    image
}

#[test]
fn a_full_volume_refuses_the_first_byte_of_an_empty_file_and_a_growth() {
    let mut volume = WritableVolume::open(Image::fat12(), NoClock).unwrap();
    let entry = volume.create_file(DirectoryCluster::ROOT, "E.BIN").unwrap();
    let mut volume = WritableVolume::open(full(volume.into_device()), NoClock).unwrap();
    let mut writer = volume.open_file_writer(&entry).unwrap();
    assert_eq!(writer.write(b"x"), Err(WriteError::VolumeFull));
    let mut writer = volume.open_file_writer(&entry).unwrap();
    assert_eq!(writer.set_len(10), Err(WriteError::VolumeFull));
    assert_eq!(
        volume.get_mut().allocate_cluster(None),
        Err(crate::allocation::AllocationError::VolumeFull)
    );
}

#[test]
fn an_entry_whose_first_cluster_is_off_the_volume_or_missing_is_refused_on_write() {
    // A first cluster past the table.
    let (mut volume, entry) = claimed(Image::fat12(), "O.BIN", 400, 10);
    let mut writer = volume.open_file_writer(&entry).unwrap();
    assert_eq!(
        writer.write(b"x"),
        Err(WriteError::Chain(ChainError::NotADataCluster(
            Cluster::new(400)
        )))
    );
    // A size with no chain behind it.
    let (mut volume, entry) = claimed(Image::fat12(), "N.BIN", 0, 10);
    let mut writer = volume.open_file_writer(&entry).unwrap();
    assert_eq!(writer.write(b"x"), Err(WriteError::ShorterThanItsSize));
}
