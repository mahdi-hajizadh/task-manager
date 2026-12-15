use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

#[derive(Default)]
pub(crate) struct ScanState(Mutex<Option<Arc<AtomicBool>>>);

#[derive(Serialize)]
pub(crate) struct DiskReport {
    path: String,
    parent: Option<String>,
    skipped: usize,
    entries: Vec<DiskEntry>,
}

#[derive(Serialize)]
struct DiskEntry {
    name: String,
    path: Option<String>,
    bytes: u64,
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Scan cancelled".into());
    }
    Ok(())
}

fn scan(root: &Path, cancel: &AtomicBool) -> Result<DiskReport, String> {
    check_cancelled(cancel)?;
    let root = root.canonicalize().map_err(|err| err.to_string())?;
    let device = root.metadata().map_err(|err| err.to_string())?.dev();
    let mut report = DiskReport {
        path: root.display().to_string(),
        parent: root.parent().map(|parent| parent.display().to_string()),
        skipped: 0,
        entries: Vec::new(),
    };
    let mut hard_links = HashSet::new();
    for child in fs::read_dir(&root).map_err(|err| err.to_string())? {
        check_cancelled(cancel)?;
        let Ok(child) = child else {
            report.skipped += 1;
            continue;
        };
        let path = child.path();
        let Ok(metadata) = path.symlink_metadata() else {
            report.skipped += 1;
            continue;
        };
        if metadata.is_symlink() || metadata.dev() != device {
            report.skipped += 1;
            continue;
        }

        let folder = if metadata.is_dir() {
            path.to_str()
        } else {
            None
        };
        let mut bytes = 0_u64;
        let mut pending = vec![(path.clone(), metadata)];
        while let Some((current, metadata)) = pending.pop() {
            check_cancelled(cancel)?;
            if metadata.is_dir() || metadata.nlink() <= 1 || hard_links.insert(metadata.ino()) {
                bytes = bytes.saturating_add(metadata.blocks().saturating_mul(512));
            }
            if !metadata.is_dir() {
                continue;
            }
            let Ok(children) = fs::read_dir(current) else {
                report.skipped += 1;
                continue;
            };
            for child in children {
                check_cancelled(cancel)?;
                let Ok(child) = child else {
                    report.skipped += 1;
                    continue;
                };
                match child.metadata() {
                    Ok(metadata) if metadata.dev() == device && !metadata.is_symlink() => {
                        pending.push((child.path(), metadata));
                    }
                    _ => report.skipped += 1,
                }
            }
        }
        report.entries.push(DiskEntry {
            name: child.file_name().to_string_lossy().into_owned(),
            path: folder.map(str::to_owned),
            bytes,
        });
    }
    report.entries.sort_by(|left, right| {
        right
            .bytes
            .cmp(&left.bytes)
            .then_with(|| left.name.cmp(&right.name))
    });
    check_cancelled(cancel)?;
    Ok(report)
}

#[tauri::command]
pub(crate) async fn analyze_disk(
    path: String,
    state: tauri::State<'_, ScanState>,
) -> Result<DiskReport, String> {
    let path = if path.trim() == "~" {
        PathBuf::from(std::env::var_os("HOME").ok_or("Home directory unavailable")?)
    } else {
        PathBuf::from(path)
    };
    if !path.is_absolute() {
        return Err("Enter an absolute folder path or ~ for Home".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut active = state.0.lock().map_err(|err| err.to_string())?;
        if active.is_some() {
            return Err("A disk scan is already running".into());
        }
        *active = Some(cancel.clone());
    }
    let result = tauri::async_runtime::spawn_blocking(move || scan(&path, &cancel)).await;
    *state.0.lock().map_err(|err| err.to_string())? = None;
    result.map_err(|err| err.to_string())?
}

#[tauri::command]
pub(crate) fn cancel_disk_analysis(state: tauri::State<'_, ScanState>) -> Result<(), String> {
    if let Some(cancel) = state.0.lock().map_err(|err| err.to_string())?.as_ref() {
        cancel.store(true, Ordering::Relaxed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn reports_allocated_bytes_and_skips_symlinks() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("task-manager-disk-{}-{stamp}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("data");
        fs::write(&file, vec![1; 8192]).unwrap();
        std::os::unix::fs::symlink(&file, root.join("link")).unwrap();
        let bytes = file.metadata().unwrap().blocks() * 512;
        let report = scan(&root, &AtomicBool::new(false));
        fs::remove_dir_all(&root).unwrap();

        let report = report.unwrap();
        assert_eq!(report.skipped, 1);
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].name, "data");
        assert_eq!(report.entries[0].bytes, bytes);
    }

    #[test]
    fn cancelled_scan_does_not_open_path() {
        assert!(matches!(
            scan(Path::new("/missing-folder"), &AtomicBool::new(true)),
            Err(error) if error == "Scan cancelled"
        ));
    }
}
