//! **Generated trees: this crate, rust-fatfs, `fsck.fat` and mtools agree about every one.**
//!
//! A seeded generator plans a tree and the writes that build it: directories several levels deep,
//! short names, long names, lower-case and mixed-case names, names outside ASCII, families of long
//! names that share a prefix and so need numbered aliases, files of sizes around the cluster
//! boundaries, appends interleaved across files so that their chains fragment, overwrites, cuts,
//! deletions, renames, and directories grown past one cluster. Each case formats a volume whose
//! cluster count may sit just either side of the FAT12/FAT16 or FAT16/FAT32 boundary.
//!
//! Then, for each case:
//!
//! - this crate runs the plan, and rust-fatfs must read the tree the plan describes, name for name
//!   and byte for byte, and count the same free clusters this crate counts;
//! - rust-fatfs runs the same plan, and this crate must read that tree;
//! - mtools copies the finished tree onto the volume, and this crate and rust-fatfs must read it.
//!
//! Every image must also pass `fsck.fat -n` and read back through mtools, where they are installed,
//! and must when `FILE_ALLOCATION_TABLE_REQUIRE_TOOLS=1`.
//!
//! `FILE_ALLOCATION_TABLE_GENERATED_CASES` sets how many cases run (default 12) and
//! `FILE_ALLOCATION_TABLE_GENERATED_FIRST_SEED` the first seed (default 1); case `n` uses seed
//! `first + n`. A failing case prints its seed and the command that runs it alone.

// Not under Miri: this suite checks volumes against the host's `fsck` and mtools through temporary
// files, which Miri's isolation refuses. The crate has no `unsafe`, and its library unit tests run
// under Miri.
#![cfg(not(miri))]

mod support;

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use file_allocation_table::{
    Cluster, DirectoryCluster, FileAllocationTableType, FormatOptions, FormatPlan, NoClock,
    SectorDevice, SectorSize, TableEntry, Volume, WritableSectorDevice, WritableVolume,
};

/// The variable that sets how many cases each direction runs.
const CASES: &str = "FILE_ALLOCATION_TABLE_GENERATED_CASES";
/// The variable that sets the first case's seed.
const FIRST_SEED: &str = "FILE_ALLOCATION_TABLE_GENERATED_FIRST_SEED";
/// Cases per direction on an ordinary `cargo test`: a few seconds in all.
const DEFAULT_CASES: u64 = 12;

/// The deepest a generated directory goes below the root.
const MAXIMUM_DEPTH: usize = 7;

// ---------------------------------------------------------------------------------------------
// The generator.

/// `SplitMix64`: small, seeded, and the same on every host.
struct Generator(u64);

impl Generator {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..bound`.
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }

    /// A number in `low..=high`.
    fn between(&mut self, low: u64, high: u64) -> u64 {
        low + self.below(high - low + 1)
    }

    /// True `percent` times in a hundred.
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

/// One step of a plan. Paths are lists of names from the root.
#[derive(Debug, Clone)]
enum Operation {
    MakeDirectory {
        parent: Vec<String>,
        name: String,
    },
    CreateFile {
        parent: Vec<String>,
        name: String,
        bytes: Vec<u8>,
        chunk: usize,
    },
    Append {
        path: Vec<String>,
        bytes: Vec<u8>,
    },
    Overwrite {
        path: Vec<String>,
        offset: usize,
        bytes: Vec<u8>,
    },
    Cut {
        path: Vec<String>,
        length_bytes: usize,
    },
    RemoveFile {
        path: Vec<String>,
    },
    RemoveDirectory {
        path: Vec<String>,
    },
    RenameFile {
        from: Vec<String>,
        parent: Vec<String>,
        name: String,
    },
}

/// What a tree holds: a file's bytes, or a directory's entries by name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    File(Vec<u8>),
    Directory(BTreeMap<String, Node>),
}

/// The volume a case formats.
#[derive(Debug, Clone, Copy)]
struct Geometry {
    sector_size_bytes: u16,
    sectors_per_cluster: u32,
    total_sectors: u64,
    kind: FileAllocationTableType,
    clusters: u32,
    /// Slots in a FAT12 or FAT16 root; 0 on FAT32, whose root grows.
    root_slots: u32,
}

impl Geometry {
    fn cluster_size_bytes(&self) -> usize {
        self.sector_size_bytes as usize * self.sectors_per_cluster as usize
    }
}

/// A format with `sectors_per_cluster` and `target` clusters, or as near as the arithmetic allows.
fn geometry_near(sector: SectorSize, sectors_per_cluster: u32, target: u32) -> Geometry {
    let plan_for = |total: u64| {
        FormatPlan::new(
            FormatOptions::new(sector, total).with_sectors_per_cluster(sectors_per_cluster),
            &mut NoClock,
        )
    };
    let mut total = u64::from(target) * u64::from(sectors_per_cluster) + 600;
    let mut best: Option<(u32, FormatPlan, u64)> = None;
    // Between the largest volume of one type and the smallest of the next lies a band of sizes no
    // type fits, since the larger type's table and reserved sectors take more. Inside it, step
    // toward the type the target count belongs to.
    let lower_type = target <= 4084 || (35_000..=65_524).contains(&target);
    for _ in 0..64 {
        let Ok(plan) = plan_for(total) else {
            let step = 16 * u64::from(sectors_per_cluster);
            total = if lower_type {
                total - step
            } else {
                total + step
            };
            continue;
        };
        let distance = plan.clusters().abs_diff(target);
        if best.as_ref().is_none_or(|(d, _, _)| distance < *d) {
            best = Some((distance, plan, total));
        }
        if distance == 0 {
            break;
        }
        let step = i64::from(target) - i64::from(plan.clusters());
        total = total.saturating_add_signed(step * i64::from(sectors_per_cluster));
    }
    let (_, plan, total) = best.expect("some size near the target formats");
    let mut probe = Memory::new(sector, total);
    plan.write_to(&mut probe).expect("the format writes");
    let root_slots = u32::from(u16::from_le_bytes([probe.bytes[17], probe.bytes[18]]));
    Geometry {
        sector_size_bytes: sector.size_bytes() as u16,
        sectors_per_cluster,
        total_sectors: total,
        kind: plan.file_allocation_table_type(),
        clusters: plan.clusters(),
        root_slots,
    }
}

/// Pick the case's volume by its seed, so that any five seeds in a row cover every kind: near
/// each type boundary, 4096-byte sectors, and any modest size.
fn pick_geometry(seed: u64, generator: &mut Generator) -> Geometry {
    match seed % 5 {
        // Either side of 4085 clusters: FAT12 up to 4084, FAT16 from 4085.
        0 => {
            let target = 4085 + generator.between(0, 6) as u32 - 3;
            geometry_near(SectorSize::Bytes512, 1, target)
        }
        // Either side of 65525 clusters: FAT16 up to 65524, FAT32 from 65525.
        1 => {
            let target = 65525 + generator.between(0, 4) as u32 - 2;
            geometry_near(SectorSize::Bytes512, 1, target)
        }
        // A 4096-byte sector, FAT12 or FAT16.
        2 => {
            let per = *generator.pick(&[1, 2]);
            let target = generator.between(600, 6000) as u32;
            geometry_near(SectorSize::Bytes4096, per, target)
        }
        // Small clusters over a modest volume, any type the count gives.
        _ => {
            let per = *generator.pick(&[1, 2, 4, 8]);
            let target = generator.between(1200, 70_000) as u32;
            geometry_near(SectorSize::Bytes512, per, target)
        }
    }
}

/// A name for a new entry: of a style picked at random, and unique in its directory under both
/// ASCII and Unicode case folding.
fn pick_name(
    generator: &mut Generator,
    siblings: &BTreeMap<String, Node>,
    serial: &mut u32,
    longest: usize,
) -> String {
    const SHORT: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-!#$%&'()@^{}~";
    const LONG: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 +,;=[]._-";
    const WIDE: &[&str] = &[
        "\u{e9}t\u{e9}",
        "Stra\u{df}e",
        "\u{416}\u{443}\u{43a}",
        "na\u{ef}ve",
        "\u{3a9}mega",
        "\u{c5}ngstr\u{f6}m",
    ];
    loop {
        *serial += 1;
        let short = |generator: &mut Generator, bound: u64| -> String {
            let length = generator.between(1, bound);
            (0..length)
                .map(|_| {
                    // Never a `~`: an explicit name of that shape could equal another's alias.
                    let byte = *generator.pick(&SHORT[..SHORT.len() - 1]);
                    byte as char
                })
                .collect()
        };
        let name = match generator.below(8) {
            // A legal 8.3 name in upper case: stored as a short entry alone.
            0 => {
                let base = short(generator, 8);
                if generator.chance(60) {
                    format!("{base}.{}", short(generator, 3))
                } else {
                    base
                }
            }
            // The same in lower case, or with the base or extension lowered.
            1 => {
                let base = short(generator, 8);
                let extension = short(generator, 3);
                match generator.below(3) {
                    0 => format!("{base}.{extension}").to_ascii_lowercase(),
                    1 => format!("{}.{extension}", base.to_ascii_lowercase()),
                    _ => format!("{base}.{}", extension.to_ascii_lowercase()),
                }
            }
            // A family that shares a long prefix: every member needs a numbered alias.
            2 | 3 => {
                let stem = *generator.pick(&["Shared Prefix", "Program Files", "photograph"]);
                format!(
                    "{stem} {:03}.{}",
                    generator.below(40),
                    generator.pick(&["txt", "data", "jpeg"])
                )
            }
            // A name outside ASCII. It starts with an ASCII letter: rust-fatfs 0.4.3 panics on a
            // name whose first character takes more than one byte, slicing it at byte 1.
            4 => format!("n{} {}.txt", *serial, generator.pick(WIDE)),
            // A long name up to 200 characters, spaces, dots and brackets allowed.
            _ => {
                let length = if generator.chance(20) {
                    generator.between(100, longest as u64)
                } else {
                    generator.between(9, 40)
                };
                let mut name: String = (0..length).map(|_| *generator.pick(LONG) as char).collect();
                // Windows strips a trailing dot or space, and this crate refuses one; a leading
                // space is legal but other readers trim it.
                while name.ends_with(['.', ' ']) || name.starts_with(' ') {
                    name = name.trim_matches([' ', '.']).to_string();
                    if name.is_empty() {
                        name = format!("n{serial}");
                    }
                }
                name
            }
        };
        let folded_ascii = name.to_ascii_lowercase();
        let folded = name.to_lowercase();
        let clash = siblings.keys().any(|other| {
            other.to_ascii_lowercase() == folded_ascii || other.to_lowercase() == folded
        });
        if !clash && name != "." && name != ".." {
            return name;
        }
    }
}

/// Slots a name takes in a directory, counted as if it always needs a long name.
fn slots(name: &str) -> u32 {
    1 + (name.encode_utf16().count() as u32).div_ceil(13)
}

/// Bytes that say which case, which file and which offset they are.
fn pattern(generator: &mut Generator, length: usize) -> Vec<u8> {
    let salt = generator.next();
    (0..length as u64)
        .map(|i| ((i.wrapping_add(salt)).wrapping_mul(0x9E37_79B9) >> 13) as u8)
        .collect()
}

/// A file length around a cluster boundary, or any small length.
fn pick_length(generator: &mut Generator, cluster: usize) -> usize {
    match generator.below(4) {
        0 => 0,
        1 | 2 => {
            let k = generator.below(5) as usize;
            (k * cluster).saturating_add_signed(generator.between(0, 2) as isize - 1)
        }
        _ => generator.below(3 * cluster as u64 + 700) as usize,
    }
}

/// Every path in `tree` with its node, directories before their contents.
fn walk<'a>(
    tree: &'a BTreeMap<String, Node>,
    prefix: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, &'a Node)>,
) {
    for (name, node) in tree {
        prefix.push(name.clone());
        out.push((prefix.clone(), node));
        if let Node::Directory(children) = node {
            walk(children, prefix, out);
        }
        prefix.pop();
    }
}

fn directory_at<'a>(
    tree: &'a mut BTreeMap<String, Node>,
    path: &[String],
) -> &'a mut BTreeMap<String, Node> {
    let mut at = tree;
    for name in path {
        at = match at.get_mut(name) {
            Some(Node::Directory(children)) => children,
            _ => panic!("the plan names a directory that is not there: {path:?}"),
        };
    }
    at
}

fn file_at<'a>(tree: &'a mut BTreeMap<String, Node>, path: &[String]) -> &'a mut Vec<u8> {
    let (name, parent) = path.split_last().expect("a file has a name");
    match directory_at(tree, parent).get_mut(name) {
        Some(Node::File(bytes)) => bytes,
        _ => panic!("the plan names a file that is not there: {path:?}"),
    }
}

/// A plan under construction: the tree so far and what is left of its space budgets.
struct Planner {
    cluster: usize,
    longest: usize,
    /// Clusters the files may still take; a third of the data area keeps a plan from filling it.
    budget: usize,
    used: usize,
    /// Root directory slots the plan may take, which a FAT12 or FAT16 root fixes in advance.
    root_budget: u32,
    root_used: u32,
    serial: u32,
    tree: BTreeMap<String, Node>,
}

impl Planner {
    fn clusters_of(&self, length: usize) -> usize {
        length.div_ceil(self.cluster)
    }

    /// Whether `name` fits in `parent`, which is the root when it is empty.
    fn root_has_room(&self, parent: &[String], name: &str) -> bool {
        !parent.is_empty() || self.root_used + slots(name) <= self.root_budget
    }

    fn take_root_slots(&mut self, parent: &[String], name: &str) {
        if parent.is_empty() {
            self.root_used += slots(name);
        }
    }

    /// A new name in `parent`, not yet inserted.
    fn fresh_name(&mut self, generator: &mut Generator, parent: &[String]) -> String {
        let siblings = directory_at(&mut self.tree, parent);
        pick_name(generator, siblings, &mut self.serial, self.longest)
    }

    fn make_directory(
        &mut self,
        generator: &mut Generator,
        parent: Vec<String>,
    ) -> Option<Operation> {
        let name = self.fresh_name(generator, &parent);
        if !self.root_has_room(&parent, &name) || self.used + 1 > self.budget {
            return None;
        }
        self.take_root_slots(&parent, &name);
        self.used += 1;
        directory_at(&mut self.tree, &parent)
            .insert(name.clone(), Node::Directory(BTreeMap::new()));
        Some(Operation::MakeDirectory { parent, name })
    }

    /// A burst of files into one directory sometimes grows it past a cluster.
    fn create_files(
        &mut self,
        generator: &mut Generator,
        parent: &[String],
        operations: &mut Vec<Operation>,
    ) {
        let cluster = self.cluster;
        let count = if generator.chance(15) {
            generator.between(8, 30)
        } else {
            1
        };
        for _ in 0..count {
            let name = self.fresh_name(generator, parent);
            let length = pick_length(generator, cluster);
            if !self.root_has_room(parent, &name)
                || self.used + self.clusters_of(length) + 1 > self.budget
            {
                break;
            }
            self.take_root_slots(parent, &name);
            // A directory that grows takes a cluster; one per file covers it.
            self.used += self.clusters_of(length) + 1;
            let bytes = pattern(generator, length);
            directory_at(&mut self.tree, parent).insert(name.clone(), Node::File(bytes.clone()));
            let chunk = *generator.pick(&[1, 7, 512, cluster - 1, cluster, cluster + 1, 1 << 20]);
            operations.push(Operation::CreateFile {
                parent: parent.to_vec(),
                name,
                bytes,
                chunk,
            });
        }
    }

    /// Appends interleave the files' chains.
    fn append(&mut self, generator: &mut Generator, path: Vec<String>) -> Option<Operation> {
        let extra = if generator.chance(50) {
            self.cluster
        } else {
            pick_length(generator, self.cluster)
        };
        if self.used + self.clusters_of(extra) + 1 > self.budget {
            return None;
        }
        self.used += self.clusters_of(extra) + 1;
        let bytes = pattern(generator, extra);
        file_at(&mut self.tree, &path).extend_from_slice(&bytes);
        Some(Operation::Append { path, bytes })
    }

    fn overwrite(
        &mut self,
        generator: &mut Generator,
        path: Vec<String>,
        length: usize,
    ) -> Option<Operation> {
        let offset = generator.below(length as u64) as usize;
        let span = generator.between(1, (length - offset) as u64 + self.cluster as u64) as usize;
        if self.used + self.clusters_of(span) > self.budget {
            return None;
        }
        self.used += self.clusters_of(span);
        let bytes = pattern(generator, span);
        let file = file_at(&mut self.tree, &path);
        let end = (offset + span).max(file.len());
        file.resize(end, 0);
        file[offset..offset + span].copy_from_slice(&bytes);
        Some(Operation::Overwrite {
            path,
            offset,
            bytes,
        })
    }

    fn cut(&mut self, generator: &mut Generator, path: Vec<String>, length: usize) -> Operation {
        let cut = pick_length(generator, self.cluster).min(length);
        file_at(&mut self.tree, &path).truncate(cut);
        Operation::Cut {
            path,
            length_bytes: cut,
        }
    }

    fn remove_file(&mut self, path: Vec<String>) -> Operation {
        let (name, parent) = path.split_last().unwrap();
        directory_at(&mut self.tree, parent).remove(name);
        Operation::RemoveFile { path }
    }

    fn rename_file(
        &mut self,
        generator: &mut Generator,
        path: Vec<String>,
        parent: Vec<String>,
    ) -> Option<Operation> {
        let (old_name, old_parent) = path.split_last().unwrap();
        let name = self.fresh_name(generator, &parent);
        if !self.root_has_room(&parent, &name) {
            return None;
        }
        self.take_root_slots(&parent, &name);
        let moved = directory_at(&mut self.tree, old_parent)
            .remove(old_name)
            .unwrap();
        directory_at(&mut self.tree, &parent).insert(name.clone(), moved);
        Some(Operation::RenameFile {
            from: path,
            parent,
            name,
        })
    }

    /// One step: the operation, if the roll and the budgets allow one. A burst of files pushes its
    /// own operations and returns none.
    fn step(
        &mut self,
        generator: &mut Generator,
        operations: &mut Vec<Operation>,
    ) -> Option<Operation> {
        let mut entries = Vec::new();
        walk(&self.tree, &mut Vec::new(), &mut entries);
        let mut directories: Vec<Vec<String>> = vec![Vec::new()];
        let mut files: Vec<(Vec<String>, usize)> = Vec::new();
        for (path, node) in &entries {
            match node {
                Node::Directory(_) => directories.push(path.clone()),
                Node::File(bytes) => files.push((path.clone(), bytes.len())),
            }
        }
        // Deeper directories are likelier parents, so trees grow down as well as wide.
        let parent = if generator.chance(50) {
            directories
                .iter()
                .max_by_key(|d| (d.len(), generator.next() & 3))
                .unwrap()
                .clone()
        } else {
            generator.pick(&directories).clone()
        };
        let roll = generator.below(100);
        if roll < 14 && parent.len() < MAXIMUM_DEPTH {
            return self.make_directory(generator, parent);
        }
        if roll < 44 {
            self.create_files(generator, &parent, operations);
            return None;
        }
        if files.is_empty() {
            return None;
        }
        let (path, length) = generator.pick(&files).clone();
        match roll {
            44..=67 => self.append(generator, path),
            68..=75 if length > 0 => self.overwrite(generator, path, length),
            76..=82 => Some(self.cut(generator, path, length)),
            83..=92 => Some(self.remove_file(path)),
            _ => self.rename_file(generator, path, parent),
        }
    }
}

/// A plan for `geometry`, and the tree it leaves.
fn plan(
    generator: &mut Generator,
    geometry: &Geometry,
    longest: usize,
) -> (Vec<Operation>, BTreeMap<String, Node>) {
    let mut planner = Planner {
        cluster: geometry.cluster_size_bytes(),
        longest,
        budget: geometry.clusters as usize / 3,
        used: 0,
        root_budget: if geometry.root_slots == 0 {
            u32::MAX
        } else {
            geometry.root_slots / 2
        },
        root_used: 0,
        serial: 0,
        tree: BTreeMap::new(),
    };
    let mut operations = Vec::new();
    for _ in 0..generator.between(30, 120) {
        if let Some(operation) = planner.step(generator, &mut operations) {
            operations.push(operation);
        }
    }
    // Remove some empty directories, which frees their clusters for nothing else to reuse.
    let mut tree = planner.tree;
    let mut entries = Vec::new();
    walk(&tree, &mut Vec::new(), &mut entries);
    let empty: Vec<Vec<String>> = entries
        .iter()
        .filter(|(_, node)| matches!(node, Node::Directory(children) if children.is_empty()))
        .map(|(path, _)| path.clone())
        .collect();
    for path in empty {
        if generator.chance(40) {
            let (name, parent) = path.split_last().unwrap();
            directory_at(&mut tree, parent).remove(name);
            operations.push(Operation::RemoveDirectory { path });
        }
    }
    (operations, tree)
}

// ---------------------------------------------------------------------------------------------
// The volume in memory, and the three writers.

/// A volume held in memory, read and written one sector at a time.
struct Memory {
    bytes: Vec<u8>,
    sector: SectorSize,
}

impl Memory {
    fn new(sector: SectorSize, total_sectors: u64) -> Memory {
        Memory {
            bytes: vec![0; total_sectors as usize * sector.size_bytes()],
            sector,
        }
    }
}

impl SectorDevice for Memory {
    type Error = u64;

    fn sector_size(&self) -> SectorSize {
        self.sector
    }

    fn read_sector(&mut self, index: u64, buffer: &mut [u8]) -> Result<(), u64> {
        let start = usize::try_from(index).map_err(|_| index)? * buffer.len();
        let bytes = self.bytes.get(start..start + buffer.len()).ok_or(index)?;
        buffer.copy_from_slice(bytes);
        Ok(())
    }
}

impl WritableSectorDevice for Memory {
    fn write_sector(&mut self, index: u64, buffer: &[u8]) -> Result<(), u64> {
        let start = usize::try_from(index).map_err(|_| index)? * buffer.len();
        let bytes = self
            .bytes
            .get_mut(start..start + buffer.len())
            .ok_or(index)?;
        bytes.copy_from_slice(buffer);
        Ok(())
    }
}

/// A fresh volume of `geometry`, formatted by this crate.
fn formatted(geometry: &Geometry) -> Memory {
    let sector = SectorSize::from_bytes(geometry.sector_size_bytes).unwrap();
    let options = FormatOptions::new(sector, geometry.total_sectors)
        .with_sectors_per_cluster(geometry.sectors_per_cluster)
        .with_volume_id(0x5EED_0001);
    let plan = FormatPlan::new(options, &mut NoClock).expect("the geometry formats");
    let mut device = Memory::new(sector, geometry.total_sectors);
    plan.write_to(&mut device).expect("the format writes");
    device
}

fn joined(path: &[String]) -> String {
    path.join("/")
}

/// The directory at `path` as this crate addresses it.
fn our_directory(
    volume: &mut WritableVolume<Memory, NoClock>,
    path: &[String],
) -> DirectoryCluster {
    if path.is_empty() {
        return DirectoryCluster::ROOT;
    }
    volume
        .get_mut()
        .lookup(&joined(path))
        .unwrap_or_else(|e| panic!("{path:?}: {e:?}"))
        .directory_cluster()
        .expect("a directory")
}

/// Run `operations` through this crate's writer.
fn write_ours(device: Memory, operations: &[Operation]) -> Memory {
    let mut volume = WritableVolume::open(device, NoClock).expect("this crate opens the volume");
    for (index, operation) in operations.iter().enumerate() {
        let context = || format!("operation {index}: {operation:?}");
        match operation {
            Operation::MakeDirectory { parent, name } => {
                let at = our_directory(&mut volume, parent);
                volume
                    .create_directory(at, name)
                    .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
            }
            Operation::CreateFile {
                parent,
                name,
                bytes,
                chunk,
            } => {
                let at = our_directory(&mut volume, parent);
                let entry = volume
                    .create_file(at, name)
                    .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
                let mut writer = volume.open_file_writer(&entry).unwrap();
                for piece in bytes.chunks(*chunk) {
                    assert_eq!(
                        writer
                            .write(piece)
                            .unwrap_or_else(|e| panic!("{}: {e:?}", context())),
                        piece.len()
                    );
                }
            }
            Operation::Append { path, bytes } => {
                let entry = volume.get_mut().lookup(&joined(path)).unwrap();
                let mut writer = volume.open_file_writer(&entry).unwrap();
                writer.set_position(writer.size_bytes());
                assert_eq!(
                    writer
                        .write(bytes)
                        .unwrap_or_else(|e| panic!("{}: {e:?}", context())),
                    bytes.len()
                );
            }
            Operation::Overwrite {
                path,
                offset,
                bytes,
            } => {
                let entry = volume.get_mut().lookup(&joined(path)).unwrap();
                let mut writer = volume.open_file_writer(&entry).unwrap();
                writer.set_position(*offset as u32);
                assert_eq!(
                    writer
                        .write(bytes)
                        .unwrap_or_else(|e| panic!("{}: {e:?}", context())),
                    bytes.len()
                );
            }
            Operation::Cut { path, length_bytes } => {
                let entry = volume.get_mut().lookup(&joined(path)).unwrap();
                volume
                    .open_file_writer(&entry)
                    .unwrap()
                    .set_len(*length_bytes as u32)
                    .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
            }
            Operation::RemoveFile { path } => {
                let entry = volume.get_mut().lookup(&joined(path)).unwrap();
                volume
                    .remove_file(&entry)
                    .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
            }
            Operation::RemoveDirectory { path } => {
                let entry = volume.get_mut().lookup(&joined(path)).unwrap();
                volume
                    .remove_directory(&entry)
                    .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
            }
            Operation::RenameFile { from, parent, name } => {
                let entry = volume.get_mut().lookup(&joined(from)).unwrap();
                let at = our_directory(&mut volume, parent);
                volume
                    .rename(&entry, at, name)
                    .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
            }
        }
    }
    volume.mark_clean().unwrap();
    volume.into_device()
}

/// Run `operations` through rust-fatfs.
fn write_rust_fatfs(mut device: Memory, operations: &[Operation]) -> Memory {
    {
        let file_system = lamfat::FileSystem::new(
            lamfat::StdIoWrapper::from(Cursor::new(&mut device.bytes)),
            lamfat::FsOptions::new(),
        )
        .expect("rust-fatfs mounts the volume");
        let root = file_system.root_dir();
        for (index, operation) in operations.iter().enumerate() {
            let context = || format!("rust-fatfs, operation {index}: {operation:?}");
            match operation {
                Operation::MakeDirectory { parent, name } => {
                    let mut path = parent.clone();
                    path.push(name.clone());
                    root.create_dir(&joined(&path))
                        .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
                }
                Operation::CreateFile {
                    parent,
                    name,
                    bytes,
                    chunk,
                } => {
                    let mut path = parent.clone();
                    path.push(name.clone());
                    let mut file = root
                        .create_file(&joined(&path))
                        .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
                    for piece in bytes.chunks(*chunk) {
                        file.write_all(piece)
                            .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
                    }
                    file.flush().unwrap();
                }
                Operation::Append { path, bytes } => {
                    let mut file = root.open_file(&joined(path)).unwrap();
                    file.seek(SeekFrom::End(0)).unwrap();
                    file.write_all(bytes)
                        .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
                    file.flush().unwrap();
                }
                Operation::Overwrite {
                    path,
                    offset,
                    bytes,
                } => {
                    let mut file = root.open_file(&joined(path)).unwrap();
                    file.seek(SeekFrom::Start(*offset as u64)).unwrap();
                    file.write_all(bytes)
                        .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
                    file.flush().unwrap();
                }
                Operation::Cut { path, length_bytes } => {
                    let mut file = root.open_file(&joined(path)).unwrap();
                    file.seek(SeekFrom::Start(*length_bytes as u64)).unwrap();
                    file.truncate()
                        .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
                    file.flush().unwrap();
                }
                Operation::RemoveFile { path } | Operation::RemoveDirectory { path } => {
                    root.remove(&joined(path))
                        .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
                }
                Operation::RenameFile { from, parent, name } => {
                    let mut to = parent.clone();
                    to.push(name.clone());
                    root.rename(&joined(from), &root, &joined(&to))
                        .unwrap_or_else(|e| panic!("{}: {e:?}", context()));
                }
            }
        }
        drop(root);
        file_system.unmount().expect("rust-fatfs unmounts");
    }
    device
}

/// Lay `tree` out under `at` on the host.
fn materialize(tree: &BTreeMap<String, Node>, at: &Path) {
    for (name, node) in tree {
        let path = at.join(name);
        match node {
            Node::File(bytes) => std::fs::write(&path, bytes).expect("write a host file"),
            Node::Directory(children) => {
                std::fs::create_dir(&path).expect("make a host directory");
                materialize(children, &path);
            }
        }
    }
}

/// A fresh scratch directory for `label`.
fn scratch(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "file-allocation-table-generated-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("make a scratch directory");
    path
}

/// Whether mtools runs on this host.
fn mtools_present() -> bool {
    let present = Command::new("mdir").arg("-V").output().is_ok();
    if !present {
        support::tool_missing("no mtools on this host; the mtools comparisons are skipped");
    }
    present
}

/// Run the mtools command `tool` on `image`; it must succeed.
fn mtools(tool: &str, image: &Path, arguments: &[&std::ffi::OsStr], label: &str) {
    let output = Command::new(tool)
        .arg("-i")
        .arg(image)
        .args(arguments)
        // No configuration file of the host's or the user's changes what the tools do, the image
        // has no cylinder geometry to check, and names outside ASCII cross as UTF-8.
        .env("MTOOLSRC", "/dev/null")
        .env("MTOOLS_SKIP_CHECK", "1")
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .expect("run mtools");
    assert!(
        output.status.success(),
        "{label}: {tool} {arguments:?} failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Have mtools copy `tree` onto `device`.
fn write_mtools(device: Memory, tree: &BTreeMap<String, Node>, label: &str) -> Memory {
    let directory = scratch(&format!("{label}-in"));
    let host = directory.join("tree");
    std::fs::create_dir(&host).unwrap();
    materialize(tree, &host);
    let image = directory.join("volume.img");
    std::fs::write(&image, &device.bytes).unwrap();
    if !tree.is_empty() {
        let mut arguments: Vec<std::ffi::OsString> = vec!["-s".into(), "-Q".into()];
        for name in tree.keys() {
            arguments.push(host.join(name).into_os_string());
        }
        arguments.push("::/".into());
        let arguments: Vec<&std::ffi::OsStr> = arguments.iter().map(|a| a.as_os_str()).collect();
        mtools("mcopy", &image, &arguments, label);
    }
    let bytes = std::fs::read(&image).unwrap();
    let _ = std::fs::remove_dir_all(&directory);
    Memory {
        bytes,
        sector: device.sector,
    }
}

// ---------------------------------------------------------------------------------------------
// The readers.

/// The tree under `directory` as rust-fatfs reads it.
fn read_rust_fatfs<
    IO: lamfat::ReadWriteSeek,
    TP: lamfat::TimeProvider,
    OCC: lamfat::OemCpConverter,
>(
    directory: &lamfat::Dir<'_, IO, TP, OCC>,
) -> BTreeMap<String, Node>
where
    std::io::Error: From<lamfat::Error<IO::Error>>,
{
    let mut out = BTreeMap::new();
    for entry in directory.iter() {
        let entry = entry.expect("rust-fatfs lists the directory");
        let name = entry.file_name();
        if name == "." || name == ".." {
            continue;
        }
        let node = if entry.is_dir() {
            Node::Directory(read_rust_fatfs(&entry.to_dir()))
        } else {
            let mut bytes = Vec::new();
            entry
                .to_file()
                .read_to_end(&mut bytes)
                .expect("rust-fatfs reads the file");
            assert_eq!(
                bytes.len() as u64,
                entry.len(),
                "{name}: rust-fatfs reads other than the size"
            );
            Node::File(bytes)
        };
        assert!(
            out.insert(name.clone(), node).is_none(),
            "rust-fatfs lists {name} twice"
        );
    }
    out
}

/// A short name as a reader shows it: base and extension trimmed, joined by a dot when there is an
/// extension.
fn printed(name: [u8; 11]) -> String {
    let base = String::from_utf8_lossy(&name[..8]).trim_end().to_string();
    let extension = String::from_utf8_lossy(&name[8..]).trim_end().to_string();
    if extension.is_empty() {
        base
    } else {
        format!("{base}.{extension}")
    }
}

/// The tree under `first` as this crate reads it.
fn read_ours(volume: &mut Volume<Memory>, first: DirectoryCluster) -> BTreeMap<String, Node> {
    let entries: Vec<_> = volume
        .named_entries(first)
        .take(65_536)
        .map(|e| e.expect("the directory reads"))
        .collect();
    let mut out = BTreeMap::new();
    for entry in entries {
        if entry.is_volume_label() || entry.is_dot_entry() {
            continue;
        }
        assert_eq!(
            entry.long_name_refusal(),
            None,
            "a long-name run is refused"
        );
        let name = match entry.long_name() {
            Some(long) => String::from_utf16(long.code_units()).expect("a long name is UTF-16"),
            None => printed(entry.cased_short_name()),
        };
        let node = if entry.is_directory() {
            Node::Directory(read_ours(volume, entry.directory_cluster().unwrap()))
        } else {
            let mut reader = volume.open_file_reader(&entry).expect("a file opens");
            let mut bytes = vec![0u8; entry.size_bytes() as usize];
            assert_eq!(
                reader.read(&mut bytes).expect("the file reads"),
                bytes.len(),
                "{name}"
            );
            assert!(
                matches!(reader.read(&mut [0u8; 1]), Ok(0)),
                "{name}: reads past its size"
            );
            Node::File(bytes)
        };
        assert!(
            out.insert(name.clone(), node).is_none(),
            "this crate lists {name} twice"
        );
    }
    out
}

/// The tree on the host under `at`.
fn read_host(at: &Path) -> BTreeMap<String, Node> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(at).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().expect("a UTF-8 host name");
        let node = if entry.file_type().unwrap().is_dir() {
            Node::Directory(read_host(&entry.path()))
        } else {
            Node::File(std::fs::read(entry.path()).unwrap())
        };
        out.insert(name, node);
    }
    out
}

/// The first difference between two trees, as a path and what each side holds there.
fn difference(
    expected: &BTreeMap<String, Node>,
    actual: &BTreeMap<String, Node>,
    prefix: &str,
) -> Option<String> {
    for (name, node) in expected {
        let path = format!("{prefix}/{name}");
        match (node, actual.get(name)) {
            (_, None) => {
                return Some(format!(
                    "{path} is missing; the directory holds {:?}",
                    actual.keys().collect::<Vec<_>>()
                ));
            }
            (Node::File(a), Some(Node::File(b))) if a != b => {
                let at = a
                    .iter()
                    .zip(b)
                    .position(|(x, y)| x != y)
                    .unwrap_or(a.len().min(b.len()));
                return Some(format!(
                    "{path}: {} bytes expected, {} read, first difference at {at}",
                    a.len(),
                    b.len()
                ));
            }
            (Node::Directory(a), Some(Node::Directory(b))) => {
                if let Some(found) = difference(a, b, &path) {
                    return Some(found);
                }
            }
            (Node::File(_), Some(Node::File(_))) => {}
            _ => {
                return Some(format!(
                    "{path} is a file on one side and a directory on the other"
                ));
            }
        }
    }
    actual
        .keys()
        .find(|name| !expected.contains_key(*name))
        .map(|name| format!("{prefix}/{name} is there and should not be"))
}

fn assert_same(expected: &BTreeMap<String, Node>, actual: &BTreeMap<String, Node>, what: &str) {
    if let Some(found) = difference(expected, actual, "") {
        panic!("{what}: {found}");
    }
}

/// The host's `fsck.fat`, if any.
fn fsck() -> Option<&'static str> {
    [
        "fsck.fat",
        "/usr/sbin/fsck.fat",
        "/sbin/fsck.fat",
        "fsck_msdos",
    ]
    .into_iter()
    .find(|tool| Command::new(tool).arg("--help").output().is_ok())
}

/// Everything that reads the finished image must agree with `tree`.
fn check(
    image: &Memory,
    tree: &BTreeMap<String, Node>,
    geometry: &Geometry,
    label: &str,
    mtools_present: bool,
) {
    // rust-fatfs.
    let file_system = lamfat::FileSystem::new(
        lamfat::StdIoWrapper::from(Cursor::new(image.bytes.clone())),
        lamfat::FsOptions::new(),
    )
    .expect("rust-fatfs mounts the volume");
    let expected_kind = match geometry.kind {
        FileAllocationTableType::Fat12 => lamfat::FatType::Fat12,
        FileAllocationTableType::Fat16 => lamfat::FatType::Fat16,
        _ => lamfat::FatType::Fat32,
    };
    assert_eq!(
        file_system.fat_type(),
        expected_kind,
        "{label}: rust-fatfs reads another type"
    );
    assert_same(
        tree,
        &read_rust_fatfs(&file_system.root_dir()),
        &format!("{label}: rust-fatfs"),
    );
    let their_free = file_system.stats().unwrap().free_clusters();
    drop(file_system);

    // This crate.
    let mut volume = Volume::open(Memory {
        bytes: image.bytes.clone(),
        sector: image.sector,
    })
    .expect("this crate opens the volume");
    assert_eq!(
        volume.boot_sector().clusters(),
        geometry.clusters,
        "{label}: cluster count"
    );
    assert_same(
        tree,
        &read_ours(&mut volume, DirectoryCluster::ROOT),
        &format!("{label}: this crate"),
    );
    let clusters = volume.boot_sector().clusters();
    let our_free = (2..clusters + 2)
        .filter(|&c| volume.table_entry(Cluster::new(c)).unwrap() == TableEntry::Free)
        .count() as u32;
    assert_eq!(
        our_free, their_free,
        "{label}: the free cluster counts differ"
    );
    for (path, node) in {
        let mut entries = Vec::new();
        walk(tree, &mut Vec::new(), &mut entries);
        entries
    } {
        let found = volume
            .lookup(&joined(&path).to_ascii_uppercase())
            .unwrap_or_else(|e| panic!("{label}: {path:?} upper-cased is not found: {e:?}"));
        assert_eq!(
            found.is_directory(),
            matches!(node, Node::Directory(_)),
            "{label}: {path:?}"
        );
    }

    // fsck.
    let directory = scratch(&format!("{label}-check"));
    let path = directory.join("volume.img");
    std::fs::write(&path, &image.bytes).unwrap();
    match fsck() {
        Some(tool) => {
            let output = Command::new(tool)
                .arg("-n")
                .arg(&path)
                .output()
                .expect("run fsck");
            assert!(
                output.status.success(),
                "{label}: {tool} -n refused the image:\n{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        None => support::tool_missing(
            "no fsck.fat or fsck_msdos on this host; the fsck check is skipped",
        ),
    }

    // mtools copies the whole tree out, and the host tree must equal it.
    if mtools_present && !tree.is_empty() {
        let out = directory.join("out");
        std::fs::create_dir(&out).unwrap();
        let arguments: [&std::ffi::OsStr; 4] = [
            "-s".as_ref(),
            "-n".as_ref(),
            "::/*".as_ref(),
            out.as_os_str(),
        ];
        mtools("mcopy", &path, &arguments, label);
        assert_same(tree, &read_host(&out), &format!("{label}: mtools"));
    }
    let _ = std::fs::remove_dir_all(&directory);
}

// ---------------------------------------------------------------------------------------------
// The cases.

/// Which writer builds the tree.
#[derive(Debug, Clone, Copy)]
enum Writer {
    ThisCrate,
    RustFatfs,
    Mtools,
}

fn environment_number(name: &str, default: u64) -> u64 {
    match std::env::var(name) {
        Ok(text) => text
            .parse()
            .unwrap_or_else(|_| panic!("{name}={text} is not a number")),
        Err(_) => default,
    }
}

/// Run one case of `writer` from `seed`.
fn case(writer: Writer, seed: u64, mtools_present: bool) {
    let mut generator = Generator(seed);
    let geometry = pick_geometry(seed, &mut generator);
    // mtools 4.0 cannot grow a directory by two clusters for one name: with every slot of a full
    // directory taken, it refuses a name of more slots than a cluster holds. Names it writes stay
    // within one cluster's slots; the other writers take names up to 200 characters.
    let longest = match writer {
        Writer::Mtools => 200.min(13 * (geometry.cluster_size_bytes() / 32 - 1)),
        _ => 200,
    };
    let (operations, tree) = plan(&mut generator, &geometry, longest);
    let label = format!("{writer:?}-seed-{seed}");
    let mut entries = Vec::new();
    walk(&tree, &mut Vec::new(), &mut entries);
    let files = entries
        .iter()
        .filter(|(_, node)| matches!(node, Node::File(_)))
        .count();
    let depth = entries
        .iter()
        .map(|(path, _)| path.len())
        .max()
        .unwrap_or(0);
    eprintln!(
        "{label}: {:?}, {} clusters of {} bytes, {} operations, {files} files, {} directories, depth {depth}",
        geometry.kind,
        geometry.clusters,
        geometry.cluster_size_bytes(),
        operations.len(),
        entries.len() - files,
    );
    let image = match writer {
        Writer::ThisCrate => write_ours(formatted(&geometry), &operations),
        Writer::RustFatfs => write_rust_fatfs(formatted(&geometry), &operations),
        Writer::Mtools => write_mtools(formatted(&geometry), &tree, &label),
    };
    check(&image, &tree, &geometry, &label, mtools_present);
}

/// Run every case for `writer`, saying which seed failed.
fn cases(writer: Writer, test: &str) {
    let mtools_present = mtools_present();
    if matches!(writer, Writer::Mtools) && !mtools_present {
        return;
    }
    let count = environment_number(CASES, DEFAULT_CASES);
    let first = environment_number(FIRST_SEED, 1);
    for seed in first..first + count {
        let outcome =
            std::panic::catch_unwind(AssertUnwindSafe(|| case(writer, seed, mtools_present)));
        if let Err(panic) = outcome {
            eprintln!(
                "seed {seed} failed; replay it alone with\n  \
                 {FIRST_SEED}={seed} {CASES}=1 cargo test --test the_generated_trees_agree {test} -- --nocapture"
            );
            std::panic::resume_unwind(panic);
        }
    }
    eprintln!("{writer:?}: seeds {first} to {} agree", first + count - 1);
}

#[test]
fn trees_this_crate_writes_read_the_same_everywhere() {
    cases(
        Writer::ThisCrate,
        "trees_this_crate_writes_read_the_same_everywhere",
    );
}

#[test]
fn trees_rust_fatfs_writes_read_the_same_everywhere() {
    cases(
        Writer::RustFatfs,
        "trees_rust_fatfs_writes_read_the_same_everywhere",
    );
}

#[test]
fn trees_mtools_writes_read_the_same_everywhere() {
    cases(
        Writer::Mtools,
        "trees_mtools_writes_read_the_same_everywhere",
    );
}

/// The generator is the same on every host, so a seed printed by one replays on another.
#[test]
fn the_generator_is_fixed() {
    let mut generator = Generator(1);
    let first: Vec<u64> = (0..3).map(|_| generator.next()).collect();
    assert_eq!(
        first,
        [
            0x910A_2DEC_8902_5CC1,
            0xBEEB_8DA1_658E_EC67,
            0xF893_A2EE_FB32_555E
        ]
    );
}
