//! Files the user drops or pastes into a job's terminal (R1–R6): they are
//! stored under `<workdir>/.xherd/uploads/` through the runner (so they belong
//! to the agents' user), within three live limits, and read back by path.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use xherd_core::new::NewFile;

use crate::{ActionError, Daemon, UserAction, workdir_of};

fn fail(code: &'static str, message: impl Into<String>) -> ActionError {
    ActionError {
        code,
        message: message.into(),
    }
}

fn io(e: std::io::Error) -> ActionError {
    fail("io", e.to_string())
}

fn mib(n: u64) -> String {
    format!("{} MiB", n / (1024 * 1024))
}

/// Bytes and files the job's uploads folder holds now (only regular files).
fn usage(dir: &Path) -> Result<(u64, usize), ActionError> {
    let (mut bytes, mut files) = (0u64, 0usize);
    for e in std::fs::read_dir(dir).map_err(io)? {
        let m = e.map_err(io)?.metadata().map_err(io)?;
        if m.is_file() {
            bytes += m.len();
            files += 1;
        }
    }
    Ok((bytes, files))
}

/// One upload request: the limits read when it began, and the files it made so
/// far (removed again by `abort`). The daemon-wide upload lock is held only
/// while a file is checked and stored, never while the request's body arrives.
pub struct Upload {
    lock: Arc<tokio::sync::Mutex<()>>,
    dir: PathBuf,
    max_bytes: u64,
    max_job_bytes: u64,
    max_files: usize,
    created: Vec<PathBuf>,
}

impl Upload {
    /// The largest file this upload takes (`uploadMaxBytes`).
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// The most bytes the job's uploads may hold in all (`uploadMaxJobBytes`).
    pub fn max_job_bytes(&self) -> u64 {
        self.max_job_bytes
    }

    /// Store one file. `name` is the client's name, cleaned here; a taken name
    /// gets a number. Over a limit is `too_large`, and nothing is written.
    pub async fn add(&mut self, name: &str, bytes: &[u8]) -> Result<PathBuf, ActionError> {
        let len = bytes.len() as u64;
        if len > self.max_bytes {
            return Err(fail(
                "too_large",
                format!("a file is larger than {}", mib(self.max_bytes)),
            ));
        }
        // Held from the count to the write, so concurrent uploads to the same
        // job cannot both pass the limits.
        let _guard = self.lock.lock().await;
        let (held_bytes, held_files) = usage(&self.dir)?;
        if held_files + 1 > self.max_files {
            return Err(fail(
                "too_large",
                format!("a job takes at most {} uploaded files", self.max_files),
            ));
        }
        if held_bytes + len > self.max_job_bytes {
            return Err(fail(
                "too_large",
                format!(
                    "a job's uploads may hold at most {} in all",
                    mib(self.max_job_bytes)
                ),
            ));
        }
        let clean = xherd_core::upload::clean_name(name);
        let path = xherd_core::runner::create_file(&self.dir, &clean, bytes, 0o664)
            .await
            .map_err(io)?;
        self.created.push(path.clone());
        Ok(path)
    }

    /// Done: the paths stored, in the order of `add`.
    pub fn finish(mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.created)
    }

    /// Refused midway: remove what this request stored (R3).
    pub async fn abort(mut self) {
        let created = std::mem::take(&mut self.created);
        remove_stored(created, &self.dir).await;
    }
}

fn check_limits(
    files: &[NewFile],
    max_bytes: u64,
    max_job_bytes: u64,
    max_files: usize,
) -> Result<(), ActionError> {
    if files.len() > max_files {
        return Err(fail(
            "too_large",
            format!("a job takes at most {max_files} uploaded files"),
        ));
    }
    if files.iter().any(|f| f.bytes.len() as u64 > max_bytes) {
        return Err(fail(
            "too_large",
            format!("a file is larger than {}", mib(max_bytes)),
        ));
    }
    let total: u64 = files.iter().map(|f| f.bytes.len() as u64).sum();
    if total > max_job_bytes {
        return Err(fail(
            "too_large",
            format!(
                "a job's uploads may hold at most {} in all",
                mib(max_job_bytes)
            ),
        ));
    }
    Ok(())
}

/// The sentence appended to a new job's first prompt: the stored files' paths,
/// one per line. Empty when there are none. Fixed text, not a pack template.
pub fn attached_block(paths: &[PathBuf]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let mut s = String::from("Files the user attached (read them when they matter):\n");
    for p in paths {
        s.push_str("- ");
        s.push_str(&p.display().to_string());
        s.push('\n');
    }
    s
}

/// Remove files an upload stored. A failure is logged; the rest still go.
async fn remove_stored(paths: Vec<PathBuf>, dir: &Path) {
    for p in &paths {
        if let Err(e) = xherd_core::runner::remove_file(p, dir).await {
            tracing::warn!(path = %p.display(), error = %e, "upload rollback failed");
        }
    }
}

impl Drop for Upload {
    /// A request dropped before `finish` or `abort` (the client went away
    /// midway) keeps nothing either (R3, F02).
    fn drop(&mut self) {
        let created = std::mem::take(&mut self.created);
        if created.is_empty() {
            return;
        }
        let dir = self.dir.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move { remove_stored(created, &dir).await });
        }
    }
}

impl Daemon {
    /// Start an upload for job `who`: the job must have a worktree (R5) and the
    /// limits are read now (R3a). Creates `.xherd/uploads/` under the upload lock.
    pub async fn begin_upload(&self, who: &str) -> Result<Upload, ActionError> {
        let a = self.action(who, UserAction::Get).await?;
        self.begin_upload_in(workdir_of(&a)?).await
    }

    /// Start an upload into the worktree at `wd`, for a job that has no actor
    /// yet (files attached to a new job).
    pub async fn begin_upload_in(&self, wd: &Path) -> Result<Upload, ActionError> {
        let c = self.live_config();
        let dir = wd.join(".xherd").join("uploads");
        {
            let _guard = self.uploads.lock().await;
            match std::fs::symlink_metadata(&dir) {
                Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
                    return Err(fail("bad_path", ".xherd/uploads is not a folder"));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    xherd_core::runner::mkdir(&dir, 0o2775).await.map_err(io)?;
                }
                Err(e) => return Err(io(e)),
            }
        }
        Ok(Upload {
            lock: self.uploads.clone(),
            dir,
            max_bytes: c.upload_max_bytes,
            max_job_bytes: c.upload_max_job_bytes,
            max_files: c.upload_max_files,
            created: Vec::new(),
        })
    }

    /// Refuse files attached to a new job that break a live limit (R3, R4),
    /// before anything is created. The new job's uploads folder starts empty.
    pub fn check_files(&self, files: &[NewFile]) -> Result<(), ActionError> {
        let c = self.live_config();
        check_limits(
            files,
            c.upload_max_bytes,
            c.upload_max_job_bytes,
            c.upload_max_files,
        )
    }

    /// The canonical path of a regular file under job `who`'s workdir, for a
    /// download (R6). `path` is absolute or relative to the workdir.
    pub async fn download_path(&self, who: &str, path: &str) -> Result<PathBuf, ActionError> {
        let a = self.action(who, UserAction::Get).await?;
        let wd = workdir_of(&a)?;
        let root = wd
            .canonicalize()
            .map_err(|_| fail("no_workspace", format!("{} has no worktree", a.name)))?;
        if path.is_empty() || path.contains('\0') {
            return Err(fail("bad_path", "the path is empty or not valid"));
        }
        let p = Path::new(path);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else {
            root.join(p)
        };
        let real = full
            .canonicalize()
            .map_err(|_| fail("no_such_file", format!("{path} does not exist")))?;
        if !real.starts_with(&root) {
            return Err(fail("bad_path", format!("{path} is outside the worktree")));
        }
        if !real.is_file() {
            return Err(fail("no_such_file", format!("{path} is not a file")));
        }
        Ok(real)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(len: usize) -> NewFile {
        NewFile {
            name: "a.txt".into(),
            bytes: vec![0; len],
        }
    }

    #[test]
    fn limits_count_size_and_total() {
        assert!(check_limits(&[file(5), file(5)], 5, 10, 2).is_ok());
        assert!(check_limits(&[], 5, 10, 0).is_ok());
        for (files, max, job, count) in [
            (vec![file(1), file(1), file(1)], 5, 100, 2),
            (vec![file(6)], 5, 100, 5),
            (vec![file(5), file(5), file(1)], 5, 10, 5),
        ] {
            let e = check_limits(&files, max, job, count).unwrap_err();
            assert_eq!(e.code, "too_large", "{}", e.message);
        }
    }

    #[test]
    fn attached_block_lists_paths_and_is_empty_without_files() {
        assert_eq!(attached_block(&[]), "");
        let b = attached_block(&[
            PathBuf::from("/w/.xherd/uploads/a.txt"),
            PathBuf::from("/w/.xherd/uploads/b.png"),
        ]);
        assert!(b.starts_with("Files the user attached"), "{b}");
        assert!(b.contains("- /w/.xherd/uploads/a.txt\n- /w/.xherd/uploads/b.png\n"));
    }
}
