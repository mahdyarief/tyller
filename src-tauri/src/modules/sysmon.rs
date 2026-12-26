//! Host resource usage for the status bar: CPU, memory, Tyller's own memory
//! (the app and every process it started, such as shells and their jobs),
//! the load average, the disks, and on request the size of one folder. A browser on `/app` reads it through the relay, so it
//! shows the host machine, not the browser's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use sysinfo::{DiskRefreshKind, Disks, Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// Keeps one `System` between calls: CPU usage is the change since the
/// previous refresh, so a fresh one would always read 0 %.
pub struct SysMonState {
    /// None where sysinfo cannot read this OS; the command then says so.
    system: Arc<Mutex<Option<System>>>,
}

impl Default for SysMonState {
    fn default() -> Self {
        let system = System::new().ok().map(|mut system| {
            // The first sample is the baseline the first reading compares to.
            system.refresh_cpu_usage();
            system
        });
        Self {
            system: Arc::new(Mutex::new(system)),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUsage {
    /// All cores together, 0–100.
    pub cpu_percent: f32,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    /// Resident memory of Tyller and every process below it.
    pub tyller_bytes: u64,
    /// The one-minute load average; none where the OS has none (Windows).
    pub load1: Option<f64>,
    /// Logical CPUs, so the card can say what 100 % means.
    pub cpu_count: usize,
    /// The machine's name, so a browser on /app sees which host it reads.
    pub host_name: Option<String>,
    /// Every real disk, largest mount first; empty where none can be read.
    pub disks: Vec<DiskInfo>,
}

#[derive(Debug, Clone, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    /// Where it is mounted: `/`, `/home`, `C:\`.
    pub mount_point: String,
    /// The device or volume label: `/dev/sda2`, `Local Disk`.
    pub name: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub removable: bool,
}

/// One row per disk worth showing, from (name, mount, file system, total,
/// available, removable). Pseudo and image file systems (snap's squashfs,
/// overlays, RAM disks) and empty ones are dropped; a device mounted twice
/// (bind mounts) keeps its shortest mount point.
pub(crate) fn real_disks(
    raw: impl IntoIterator<Item = (String, String, String, u64, u64, bool)>,
) -> Vec<DiskInfo> {
    const PSEUDO: [&str; 8] = [
        "squashfs", "overlay", "tmpfs", "devtmpfs", "ramfs", "efivarfs", "proc", "sysfs",
    ];
    let mut by_device: HashMap<String, DiskInfo> = HashMap::new();
    for (name, mount_point, fs, total, available, removable) in raw {
        if total == 0 || PSEUDO.contains(&fs.as_str()) || name.starts_with("/dev/loop") {
            continue;
        }
        let disk = DiskInfo {
            used_bytes: total.saturating_sub(available),
            total_bytes: total,
            removable,
            // Unnamed volumes (common on Windows) are told apart by mount.
            name: if name.is_empty() {
                mount_point.clone()
            } else {
                name
            },
            mount_point,
        };
        match by_device.get(&disk.name) {
            Some(kept) if kept.mount_point.len() <= disk.mount_point.len() => {}
            _ => {
                by_device.insert(disk.name.clone(), disk);
            }
        }
    }
    let mut disks: Vec<DiskInfo> = by_device.into_values().collect();
    disks.sort_by(|a, b| {
        b.total_bytes
            .cmp(&a.total_bytes)
            .then_with(|| a.mount_point.cmp(&b.mount_point))
    });
    disks
}

fn read_disks() -> Vec<DiskInfo> {
    let Ok(disks) =
        Disks::new_with_refreshed_list_specifics(DiskRefreshKind::nothing().with_storage())
    else {
        return Vec::new();
    };
    real_disks(disks.iter().map(|disk| {
        (
            disk.name().to_string_lossy().into_owned(),
            disk.mount_point().to_string_lossy().into_owned(),
            disk.file_system().to_string_lossy().into_owned(),
            disk.total_space(),
            disk.available_space(),
            disk.is_removable(),
        )
    }))
}

/// Resident memory of `root` and all its descendants. `processes` maps each
/// pid to its parent and its resident bytes. A cycle in the parent links
/// (pid reuse) cannot loop: each pid is counted once.
pub(crate) fn tree_bytes(processes: &HashMap<u32, (Option<u32>, u64)>, root: u32) -> u64 {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&pid, &(parent, _)) in processes {
        if let Some(parent) = parent {
            if parent != pid {
                children.entry(parent).or_default().push(pid);
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![root];
    let mut total = 0;
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        if let Some(&(_, bytes)) = processes.get(&pid) {
            total += bytes;
        }
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    total
}

fn sample(system: &mut System) -> ResourceUsage {
    system.refresh_cpu_usage();
    system.refresh_memory();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        // Without `without_tasks`, Linux lists every thread as a process
        // sharing its parent's memory, and the tree sum counted it once per
        // thread (49 GB for a 1 GB Tyller).
        ProcessRefreshKind::nothing().with_memory().without_tasks(),
    );
    let processes: HashMap<u32, (Option<u32>, u64)> = system
        .processes()
        .iter()
        .filter(|(_, process)| process.thread_kind().is_none())
        .map(|(pid, process)| {
            (
                pid.as_u32(),
                (process.parent().map(Pid::as_u32), process.memory()),
            )
        })
        .collect();
    // Windows has no load average; there sysinfo reports an error or zeros.
    let load1 = if cfg!(windows) {
        None
    } else {
        System::load_average().ok().map(|load| load.one)
    };
    ResourceUsage {
        cpu_percent: system.global_cpu_usage(),
        mem_used_bytes: system.used_memory(),
        mem_total_bytes: system.total_memory(),
        tyller_bytes: tree_bytes(&processes, std::process::id()),
        load1,
        cpu_count: system.cpus().len(),
        host_name: System::host_name().ok(),
        disks: read_disks(),
    }
}

/// Scoped variant of `sys_resource_usage`: same sample, no error path, so a
/// browser card degrades to zeros instead of failing when sysinfo is absent.
pub(crate) fn sample_for_remote(state: &SysMonState) -> ResourceUsage {
    let mut guard = state.system.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_mut() {
        Some(system) => sample(system),
        None => ResourceUsage {
            cpu_percent: 0.0,
            mem_used_bytes: 0,
            mem_total_bytes: 0,
            tyller_bytes: 0,
            load1: None,
            cpu_count: 0,
            host_name: None,
            disks: Vec::new(),
        },
    }
}

/// The one disk whose mount point is the longest prefix of `path`.
pub(crate) fn disk_for(path: &Path, disks: &[DiskInfo]) -> Option<(u64, u64)> {
    disks
        .iter()
        .filter(|disk| path.starts_with(&disk.mount_point))
        .max_by_key(|disk| disk.mount_point.len())
        .map(|disk| (disk.used_bytes, disk.total_bytes))
}

/// How long a folder may be walked before the answer is "at least this".
pub(crate) const FOLDER_WALK_LIMIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Serialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FolderSize {
    /// The files' sizes added up (their length, not blocks on disk).
    pub bytes: u64,
    pub files: u64,
    pub folders: u64,
    /// False when the walk ran out of time: the figures are a lower bound.
    pub complete: bool,
    /// Entries that could not be read (permissions); they count as nothing.
    pub unreadable: u64,
}

/// Adds up everything below `root` without following symbolic links, so a
/// link to `/` or a loop can't run away. Stops at `deadline`.
pub(crate) fn folder_size(root: &Path, deadline: Instant) -> Result<FolderSize, String> {
    let meta = std::fs::symlink_metadata(root).map_err(|e| e.to_string())?;
    if !meta.is_dir() {
        return Err("not a folder".to_string());
    }
    let mut size = FolderSize {
        bytes: 0,
        files: 0,
        folders: 0,
        complete: true,
        unreadable: 0,
    };
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if Instant::now() >= deadline {
            size.complete = false;
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            size.unreadable += 1;
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                size.unreadable += 1;
                continue;
            };
            // DirEntry::metadata does not follow links on any platform.
            let Ok(meta) = entry.metadata() else {
                size.unreadable += 1;
                continue;
            };
            if meta.is_dir() {
                size.folders += 1;
                stack.push(entry.path());
            } else if meta.is_file() {
                size.files += 1;
                size.bytes += meta.len();
            }
        }
    }
    Ok(size)
}

/// The size of one folder on the host, for the status bar card. It walks the
/// whole tree, so it runs on a blocking worker and gives up after
/// `FOLDER_WALK_LIMIT` with what it has.
#[tauri::command]
#[specta::specta]
pub async fn sys_folder_size(path: String) -> Result<FolderSize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        folder_size(Path::new(&path), Instant::now() + FOLDER_WALK_LIMIT)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// One reading of the host's resources. It walks every process, so it runs
/// on a blocking worker, never on the main thread a sync command would use.
#[tauri::command]
#[specta::specta]
pub async fn sys_resource_usage(
    state: tauri::State<'_, SysMonState>,
) -> Result<ResourceUsage, String> {
    let system = Arc::clone(&state.system);
    tauri::async_runtime::spawn_blocking(move || {
        let mut guard = system.lock().unwrap_or_else(|e| e.into_inner());
        let system = guard
            .as_mut()
            .ok_or_else(|| "resource usage is not available on this system".to_string())?;
        Ok(sample(system))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[(u32, Option<u32>, u64)]) -> HashMap<u32, (Option<u32>, u64)> {
        rows.iter()
            .map(|&(pid, parent, bytes)| (pid, (parent, bytes)))
            .collect()
    }

    #[test]
    fn counts_the_app_and_every_process_below_it() {
        // 10 is Tyller; 11 and 12 are shells; 13 is a job in shell 11.
        let processes = table(&[
            (1, None, 1_000),
            (10, Some(1), 100),
            (11, Some(10), 20),
            (12, Some(10), 30),
            (13, Some(11), 5),
            (20, Some(1), 7_000),
        ]);
        assert_eq!(tree_bytes(&processes, 10), 155);
    }

    #[test]
    fn a_parent_cycle_is_counted_once() {
        let processes = table(&[(10, Some(11), 100), (11, Some(10), 20), (12, Some(12), 3)]);
        assert_eq!(tree_bytes(&processes, 10), 120);
        assert_eq!(tree_bytes(&processes, 12), 3);
    }

    #[test]
    fn an_unknown_root_has_no_memory() {
        assert_eq!(tree_bytes(&table(&[(1, None, 9)]), 42), 0);
    }

    fn raw(
        name: &str,
        mount: &str,
        fs: &str,
        total: u64,
        available: u64,
    ) -> (String, String, String, u64, u64, bool) {
        (
            name.into(),
            mount.into(),
            fs.into(),
            total,
            available,
            false,
        )
    }

    #[test]
    fn lists_real_disks_largest_first_without_pseudo_ones() {
        let disks = real_disks([
            raw("/dev/mapper/root", "/", "ext4", 100, 40),
            raw("/dev/mapper/home", "/home", "ext4", 800, 700),
            raw("/dev/loop3", "/snap/core/1", "squashfs", 60, 0),
            raw("tmpfs", "/run", "tmpfs", 8, 8),
            raw("/dev/mapper/home", "/home/ada/bind", "ext4", 800, 700),
            raw("", "D:\\", "NTFS", 50, 25),
            raw("/dev/sdz", "/empty", "ext4", 0, 0),
        ]);
        let shown: Vec<(&str, u64, u64)> = disks
            .iter()
            .map(|d| (d.mount_point.as_str(), d.used_bytes, d.total_bytes))
            .collect();
        assert_eq!(
            shown,
            [("/home", 100, 800), ("/", 60, 100), ("D:\\", 25, 50)]
        );
        assert_eq!(
            disks[2].name, "D:\\",
            "an unnamed volume is named by its mount"
        );
    }

    #[test]
    fn a_folder_adds_up_its_files_at_every_depth() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), b"12345").unwrap();
        std::fs::create_dir_all(dir.path().join("sub/deeper")).unwrap();
        std::fs::write(dir.path().join("sub/b.bin"), vec![0u8; 100]).unwrap();
        std::fs::write(dir.path().join("sub/deeper/c"), b"xy").unwrap();
        let size = folder_size(dir.path(), Instant::now() + Duration::from_secs(5)).unwrap();
        assert_eq!(
            size,
            FolderSize {
                bytes: 107,
                files: 3,
                folders: 2,
                complete: true,
                unreadable: 0
            }
        );
    }

    #[test]
    fn a_walk_out_of_time_says_its_figures_are_a_lower_bound() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), b"1").unwrap();
        let size = folder_size(dir.path(), Instant::now()).unwrap();
        assert!(!size.complete);
    }

    #[test]
    fn a_file_is_not_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, b"1").unwrap();
        assert!(folder_size(&file, Instant::now() + Duration::from_secs(1)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), b"123").unwrap();
        std::os::unix::fs::symlink("/", dir.path().join("root")).unwrap();
        std::os::unix::fs::symlink(dir.path(), dir.path().join("loop")).unwrap();
        let size = folder_size(dir.path(), Instant::now() + Duration::from_secs(5)).unwrap();
        assert_eq!((size.bytes, size.files, size.folders), (3, 1, 0));
    }

    #[test]
    fn a_reading_covers_this_process_and_the_host() {
        let state = SysMonState::default();
        let mut guard = state.system.lock().unwrap();
        let usage = sample(guard.as_mut().expect("sysinfo supports this OS"));
        assert!(usage.mem_total_bytes > 0);
        assert!(usage.mem_used_bytes <= usage.mem_total_bytes);
        assert!(usage.tyller_bytes > 0, "the test process itself has memory");
        // Threads share their process's memory; counted once each, the sum
        // ran past the machine's total.
        assert!(usage.tyller_bytes <= usage.mem_total_bytes);
        assert!((0.0..=100.0).contains(&usage.cpu_percent));
        assert!(usage.cpu_count > 0);
        if cfg!(windows) {
            assert!(usage.load1.is_none());
        }
        assert!(!usage.disks.is_empty(), "the disk this test runs from");
        assert!(usage.disks.iter().all(|d| d.used_bytes <= d.total_bytes));
    }
}

#[cfg(test)]
mod remote_tests {
    use super::*;

    fn disk(mount: &str, used: u64, total: u64) -> DiskInfo {
        DiskInfo {
            name: mount.into(),
            mount_point: mount.into(),
            used_bytes: used,
            total_bytes: total,
            removable: false,
        }
    }

    #[test]
    fn disk_for_picks_longest_mount_prefix() {
        let disks = vec![
            disk("/", 10, 100),
            disk("/home", 20, 200),
            disk("/home/u", 30, 300),
        ];
        assert_eq!(disk_for(Path::new("/home/u/proj"), &disks), Some((30, 300)));
        assert_eq!(disk_for(Path::new("/home/x"), &disks), Some((20, 200)));
        assert_eq!(disk_for(Path::new("/etc"), &disks), Some((10, 100)));
        // Prefix by path component, not raw string.
        assert_eq!(disk_for(Path::new("/homework"), &disks), Some((10, 100)));
    }

    #[test]
    fn sample_for_remote_never_fails_on_a_supported_host() {
        let state = SysMonState::default();
        let usage = sample_for_remote(&state);
        assert!(usage.mem_total_bytes > 0);
        assert!((0.0..=100.0).contains(&usage.cpu_percent));
    }
}
