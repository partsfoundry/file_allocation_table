//! **Machine-checked proofs (Kani) of the boot-sector parse**, each over a sector of 512 bytes
//! the solver chooses. Behind `#[cfg(kani)]`, so only `cargo kani` compiles them.
//!
//! The parse is straight-line code with no loop, so every harness covers every sector, not a
//! bounded family of them. The geometry harnesses cover the strict reading and the small FAT32
//! one. The thresholds below are written as the specification's literals rather than the crate's
//! constants, so a wrong constant cannot prove itself right.

use super::*;

/// The strict reading or the small FAT32 one, as the solver chooses, so that a harness holds for
/// both.
fn either_reading() -> OpenOptions {
    OpenOptions::new().with_small_fat32(kani::any())
}

/// Falsification: replayable
/// `falsifications/boot_sector.verification.what_the_parse_accepts_lies_inside_the_volume.patch`
/// **No sector panics the parse, and what it accepts has its regions in order inside the volume.**
/// The reserved sectors, the tables, the root region and the data clusters follow one another
/// without overlap and end at or before the last sector, and at least one cluster exists.
#[kani::proof]
fn what_the_parse_accepts_lies_inside_the_volume() {
    let sector: [u8; 512] = kani::any();
    let Ok(boot) = BootSector::parse_with(&sector, either_reading()) else {
        return;
    };
    let total = boot.total_sectors();
    let tables_end =
        u64::from(boot.reserved_sectors()) + u64::from(boot.table_count()) * boot.table_sectors();
    assert!(boot.reserved_sectors() >= 1 && boot.table_count() >= 1 && boot.table_sectors() >= 1);
    let data_start = match boot.root_directory() {
        RootDirectory::Region {
            first_sector,
            sectors,
            ..
        } => {
            assert_eq!(first_sector, tables_end);
            first_sector + sectors
        }
        RootDirectory::Cluster(_) => tables_end,
    };
    assert_eq!(boot.first_data_sector(), data_start);
    assert!(boot.clusters() >= 1);
    let data_end = data_start + u64::from(boot.clusters()) * u64::from(boot.sectors_per_cluster());
    assert!(data_end <= total);
}

/// Falsification: replayable
/// `falsifications/boot_sector.verification.the_fat_type_is_the_cluster_counts.patch` **The FAT
/// type is the cluster count's, by the specification's two thresholds**, and the `BPB` layout
/// agrees with it: FAT32 has a cluster root and FAT12 and FAT16 a fixed region.
#[kani::proof]
fn the_fat_type_is_the_cluster_counts() {
    let sector: [u8; 512] = kani::any();
    let Ok(boot) = BootSector::parse(&sector) else {
        return;
    };
    let clusters = boot.clusters();
    match boot.file_allocation_table_type() {
        FileAllocationTableType::Fat12 => assert!(clusters < 4085),
        FileAllocationTableType::Fat16 => assert!((4085..65525).contains(&clusters)),
        FileAllocationTableType::Fat32 => assert!((65525..=0x0FFF_FFF4).contains(&clusters)),
    }
    let cluster_root = matches!(boot.root_directory(), RootDirectory::Cluster(_));
    assert_eq!(
        cluster_root,
        boot.file_allocation_table_type() == FileAllocationTableType::Fat32
    );
}

/// Falsification: replayable
/// `falsifications/boot_sector.verification.the_table_has_an_entry_for_every_cluster.patch` **One
/// table holds an entry for every cluster**, the two reserved entries included, at the width the
/// FAT type gives it. A chain walk indexes the table by cluster number, so this is what keeps every
/// such index inside the table.
#[kani::proof]
fn the_table_has_an_entry_for_every_cluster() {
    let sector: [u8; 512] = kani::any();
    let Ok(boot) = BootSector::parse_with(&sector, either_reading()) else {
        return;
    };
    let bits = match boot.file_allocation_table_type() {
        FileAllocationTableType::Fat12 => 12u64,
        FileAllocationTableType::Fat16 => 16,
        FileAllocationTableType::Fat32 => 32,
    };
    let held = boot.table_sectors() * boot.sector_size().bytes() as u64 * 8;
    assert!((u64::from(boot.clusters()) + 2) * bits <= held);
}

/// Falsification: replayable
/// `falsifications/boot_sector.verification.only_a_data_cluster_has_sectors.patch` **Every data
/// cluster maps to sectors inside the data region, and no other number maps at all.** For any
/// accepted sector and any cluster number, [`BootSector::cluster_first_sector`] answers exactly for
/// 2 to `clusters + 1`, and the whole cluster it names ends at or before the volume's last sector.
#[kani::proof]
fn only_a_data_cluster_has_sectors() {
    let sector: [u8; 512] = kani::any();
    let Ok(boot) = BootSector::parse_with(&sector, either_reading()) else {
        return;
    };
    let cluster: u32 = kani::any();
    let is_data = cluster >= 2 && u64::from(cluster) < u64::from(boot.clusters()) + 2;
    match boot.cluster_first_sector(crate::Cluster::new(cluster)) {
        Some(first) => {
            assert!(is_data);
            assert!(first >= boot.first_data_sector());
            let end = first + u64::from(boot.sectors_per_cluster());
            assert!(end <= boot.total_sectors());
        }
        None => assert!(!is_data),
    }
}

/// Falsification: replayable
/// `falsifications/boot_sector.verification.the_small_fat32_reading_differs_only_under_the_floor.patch`
/// **The small FAT32 reading parses a sector differently from the strict one only where the strict
/// one refuses its layout**, and what it accepts there is FAT32 under 65525 clusters, with its root
/// in a cluster chain.
#[kani::proof]
fn the_small_fat32_reading_differs_only_under_the_floor() {
    let sector: [u8; 512] = kani::any();
    let strict = BootSector::parse(&sector);
    let small = BootSector::parse_with(&sector, OpenOptions::new().with_small_fat32(true));
    if small == strict {
        return;
    }
    assert_eq!(strict, Err(ParseError::LayoutContradictsClusterCount));
    if let Ok(boot) = small {
        assert_eq!(
            boot.file_allocation_table_type(),
            FileAllocationTableType::Fat32
        );
        assert!(boot.clusters() < 65525);
        assert!(matches!(boot.root_directory(), RootDirectory::Cluster(_)));
    }
}
