//! Storage: what xherd's folders take on disk (R5).

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::Serialize;

/// Bytes counted under a folder. `partial` is set when something could not
/// be read or the deadline passed, so the real size is at least `bytes` (R5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Size {
    pub bytes: u64,
    pub partial: bool,
}

/// Size of everything under `path`. Symbolic links are not followed; a
/// missing `path` is zero bytes.
pub fn dir_size(path: &Path, deadline: Instant) -> Size {
    dir_size_except(path, &[], deadline)
}

/// Like [`dir_size`], leaving out the entries whose path is in `skip`.
pub fn dir_size_except(path: &Path, skip: &[&Path], deadline: Instant) -> Size {
    let mut size = Size::default();
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {}
        Ok(meta) => {
            if meta.is_file() {
                size.bytes = meta.len();
            }
            return size;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return size,
        Err(_) => {
            size.partial = true;
            return size;
        }
    }
    let mut stack: Vec<PathBuf> = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if Instant::now() >= deadline {
            size.partial = true;
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            size.partial = true;
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                size.partial = true;
                continue;
            };
            let p = entry.path();
            if skip.contains(&p.as_path()) {
                continue;
            }
            // `DirEntry::metadata` does not follow symbolic links.
            let Ok(meta) = entry.metadata() else {
                size.partial = true;
                continue;
            };
            if meta.is_dir() {
                stack.push(p);
            } else if meta.is_file() {
                size.bytes += meta.len();
            }
        }
    }
    size
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(30)
    }

    #[test]
    fn counts_files_and_does_not_follow_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let big = tmp.path().join("big");
        std::fs::create_dir(&big).unwrap();
        std::fs::write(big.join("blob"), vec![0u8; 10_000]).unwrap();
        let root = tmp.path().join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a"), b"12345").unwrap();
        std::fs::write(root.join("sub/b"), b"123").unwrap();
        std::os::unix::fs::symlink(&big, root.join("link")).unwrap();
        std::os::unix::fs::symlink(big.join("blob"), root.join("file-link")).unwrap();
        assert_eq!(
            dir_size(&root, later()),
            Size {
                bytes: 8,
                partial: false
            }
        );
    }

    #[test]
    fn skips_the_given_entries() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("backups")).unwrap();
        std::fs::write(tmp.path().join("backups/x"), vec![0u8; 100]).unwrap();
        std::fs::write(tmp.path().join("db"), b"1234").unwrap();
        let skip = tmp.path().join("backups");
        let size = dir_size_except(tmp.path(), &[skip.as_path()], later());
        assert_eq!(size.bytes, 4);
        assert!(!size.partial);
    }

    #[test]
    fn unreadable_folder_is_partial() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a"), b"12").unwrap();
        let locked = tmp.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("b"), b"123").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // root reads everything: nothing to check then.
        let readable = std::fs::read_dir(&locked).is_ok();
        let size = dir_size(tmp.path(), later());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if readable {
            return;
        }
        assert_eq!(
            size,
            Size {
                bytes: 2,
                partial: true
            }
        );
    }

    #[test]
    fn passed_deadline_is_partial() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a"), b"12").unwrap();
        let size = dir_size(tmp.path(), Instant::now() - Duration::from_secs(1));
        assert!(size.partial);
    }

    #[test]
    fn missing_path_is_zero() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(dir_size(&tmp.path().join("nope"), later()), Size::default());
    }
}
