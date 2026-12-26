//! Read-only block-device inventory and counter fallback. No UDisks2 means
//! no SMART/eject capability or rich drive metadata, not no disk.
use std::collections::HashMap;
use std::path::Path;

use magpie_platform::disks::{Disk, DiskKind};
use uucore::fsext::MountInfo;

use super::disk_wrapper::PartitionGrouper;
use super::stats::Stats;

fn text(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_owned())
}

pub(super) fn size(path: &Path) -> Option<u64> {
    text(path)?.parse::<u64>().ok()?.checked_mul(512)
}

pub(super) fn update_mounts(
    disk: &mut Disk,
    root: &Path,
    mounts: &HashMap<String, Vec<MountInfo>>,
) {
    let mut devices = vec![(disk.id.clone(), root.to_path_buf())];
    if let Ok(entries) = std::fs::read_dir(root) {
        devices.extend(entries.flatten().filter_map(|entry| {
            let path = entry.path();
            // Do not infer partition membership from names: the kernel exposes
            // an explicit partition attribute, including NVMe and MMC.
            if !path.join("partition").exists() {
                return None;
            }
            Some((entry.file_name().to_string_lossy().into_owned(), path))
        }));
    }
    let mut formatted_bytes = 0u64;
    for (name, path) in devices {
        let devname = format!("/dev/{name}");
        let Some(info) = mounts.get(&devname) else {
            continue;
        };
        let mut group = PartitionGrouper {
            devname: devname.clone(),
            ..Default::default()
        };
        let Some(part) = group.update_partitions(info) else {
            continue;
        };
        disk.is_system |= part.mountpoints.iter().any(|m| m == "/");
        formatted_bytes = formatted_bytes.saturating_add(size(&path.join("size")).unwrap_or(0));
        disk.partitions.insert(devname, part);
    }
    // The total formatted capacity is only known for a directly mounted whole
    // block device; partition inventory alone does not establish formatting of
    // unmounted partitions. Leave it unavailable otherwise.
    if disk.partitions.contains_key(&format!("/dev/{}", disk.id)) {
        disk.formatted_bytes = Some(formatted_bytes.min(disk.capacity_bytes));
    }
}

pub(super) fn disk(
    id: &str,
    previous: &mut HashMap<String, Stats>,
    mounts: Option<&HashMap<String, Vec<MountInfo>>>,
) -> Option<Disk> {
    let root = Path::new("/sys/block").join(id);
    let capacity_bytes = size(&root.join("size"))?;
    let sector_size = text(&root.join("queue/logical_block_size"))?.parse().ok()?;
    let kind = if id.starts_with("nvme") {
        Some(DiskKind::NvMe)
    } else if id.starts_with("sr") {
        Some(DiskKind::Optical)
    } else {
        match text(&root.join("queue/rotational")).as_deref() {
            Some("0") => Some(DiskKind::Ssd),
            Some("1") => Some(DiskKind::Hdd),
            _ => None,
        }
    };
    let mut disk = Disk {
        id: id.to_owned(),
        model: text(&root.join("device/model")).filter(|v| !v.is_empty()),
        kind: kind.map(|v| v as i32),
        capacity_bytes,
        sector_size,
        // Ejection is an operation requiring a provider, not a sysfs flag.
        ejectable: false,
        ..Default::default()
    };
    if let Some(mounts) = mounts {
        update_mounts(&mut disk, &root, mounts);
    }
    let mut current = Stats::load(id);
    if let Some(baseline) = previous.remove(id) {
        current.update(&baseline, &mut disk);
    } else {
        // First sample has cumulative totals only, never a fictitious rate.
        current.initialize_totals(&mut disk);
    }
    previous.insert(id.to_owned(), current);
    Some(disk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_size_uses_512_byte_sectors() {
        let dir = std::env::temp_dir().join(format!("magpie-kernel-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("size");
        std::fs::write(&path, "1048576\n").unwrap();
        assert_eq!(size(&path), Some(536870912));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
