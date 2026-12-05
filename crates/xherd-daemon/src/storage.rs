//! Storage: what xherd's folders take on disk (R2..R5, R8, R9).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;
use xherd_core::job::Millis;
use xherd_core::{Job, Status};
use xherd_git::Git;

use crate::Daemon;
use crate::actor::{ActionError, UserAction};
use crate::support::Change;

/// How long one report may walk folders before it answers with what it has (R5).
const REPORT_DEADLINE: Duration = Duration::from_secs(30);

/// `GET /storage` (R2, R4, R9).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageReport {
    pub measured_at: Millis,
    /// The walk stopped at its deadline: some sizes are partial.
    pub timed_out: bool,
    /// Worktrees on disk, largest first; then ended jobs without one.
    pub jobs: Vec<JobUse>,
    pub unknown: Vec<UnknownFolder>,
    pub data: DataUse,
    pub repos: FolderUse,
    /// The current or last cleanup run (filled by the cleanup task).
    pub cleanup: Option<serde_json::Value>,
}

/// One job in the report (R2, R3, R8).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobUse {
    pub job: String,
    pub name: String,
    pub status: Status,
    /// The repository's folder name.
    pub repo: Option<String>,
    pub path: Option<String>,
    /// The worktree is on disk; otherwise `size` is the job's chat and action logs.
    pub worktree: bool,
    pub size: Size,
    /// When it ended (done, cancelled), else its last activity.
    pub since: Millis,
    /// Uncommitted changes; `None` when git could not tell.
    pub dirty: Option<bool>,
    /// Commits of the branch not on `origin`; `None` when unknown or no origin.
    pub not_on_origin: Option<usize>,
    pub no_origin: Option<bool>,
    pub ended: bool,
}

/// A folder under `<workspace>/worktrees/<repo>/` no job points to (R9).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnknownFolder {
    pub repo: String,
    pub path: String,
    pub size: Size,
}

/// xherd's own data under the data root (R4).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataUse {
    pub root: String,
    pub database: Size,
    pub backups: Size,
    pub chat: Size,
    pub action_logs: Size,
    /// The rest of the root.
    pub other: Size,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderUse {
    pub path: String,
    pub size: Size,
}

/// Git's answers for one worktree (R3).
#[derive(Default)]
struct Flags {
    dirty: Option<bool>,
    not_on_origin: Option<usize>,
    no_origin: Option<bool>,
}

fn ended(status: Status) -> bool {
    matches!(status, Status::Done | Status::Cancelled)
}

/// The worktree folder of a job, when it is on disk.
fn worktree_on_disk(job: &Job) -> Option<PathBuf> {
    if job.worktree_removed_at.is_some() {
        return None;
    }
    let p = PathBuf::from(job.workdir.as_deref()?);
    std::fs::symlink_metadata(&p)
        .is_ok_and(|m| m.is_dir())
        .then_some(p)
}

async fn flags(git: &Git, job: &Job, workdir: &Path) -> Flags {
    let dirty = git.is_clean(workdir).await.ok().map(|clean| !clean);
    let Some(repo) = job.repo.as_deref().map(Path::new) else {
        return Flags {
            dirty,
            ..Flags::default()
        };
    };
    let no_origin = job.no_origin || !git.has_remote(repo, "origin").await;
    let not_on_origin = if no_origin {
        None
    } else {
        match git.unpushed(repo, &job.branch).await {
            Ok(Some(shas)) => Some(shas.len()),
            Ok(None) => match job.base.as_deref() {
                Some(base) => git
                    .count_commits(
                        repo,
                        &format!("refs/heads/{}", job.branch),
                        &format!("refs/remotes/origin/{base}"),
                    )
                    .await
                    .ok(),
                None => None,
            },
            Err(_) => None,
        }
    };
    Flags {
        dirty,
        not_on_origin,
        no_origin: Some(no_origin),
    }
}

impl Daemon {
    /// Measure the worktrees, xherd's data and the clones (R2..R5, R8, R9).
    /// Folders are walked off the actors, in one blocking task, with one
    /// deadline for the whole report.
    pub async fn storage_report(&self) -> Result<StorageReport, ActionError> {
        let jobs = self.store.list_jobs().await.map_err(crate::agents::store)?;
        let git = Git::new("git");
        let mut rows = Vec::new();
        for job in &jobs {
            let worktree = worktree_on_disk(job);
            if worktree.is_none() && !ended(job.status) {
                continue;
            }
            let flags = match &worktree {
                Some(w) => flags(&git, job, w).await,
                None => Flags::default(),
            };
            rows.push(JobUse {
                job: job.id.clone(),
                name: job.name.clone(),
                status: job.status,
                repo: job.repo.as_deref().and_then(|r| {
                    Path::new(r)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                }),
                path: job.workdir.clone(),
                worktree: worktree.is_some(),
                size: Size::default(),
                since: if ended(job.status) {
                    job.status_since
                } else {
                    job.last_activity
                },
                dirty: flags.dirty,
                not_on_origin: flags.not_on_origin,
                no_origin: flags.no_origin,
                ended: ended(job.status),
            });
        }

        let workspace = self.config.workspace_root();
        let input = Walk {
            root: self.paths.root.clone(),
            db: self.paths.db(),
            backups: self.backup_dir(),
            workspace,
            workdirs: jobs.iter().filter_map(|j| j.workdir.clone()).collect(),
        };
        let paths = self.paths.clone();
        let measured_at = self.clock.now();
        let report = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + REPORT_DEADLINE;
            for row in &mut rows {
                row.size = if row.worktree {
                    row.path
                        .as_deref()
                        .map(|p| dir_size(Path::new(p), deadline))
                        .unwrap_or_default()
                } else {
                    let chat = dir_size(&paths.chat_dir(&row.job), deadline);
                    let logs = dir_size(&paths.root.join("action-logs").join(&row.job), deadline);
                    add(chat, logs)
                };
            }
            // Largest worktrees first (R2); ended jobs without one after them.
            rows.sort_by(|a, b| {
                b.worktree
                    .cmp(&a.worktree)
                    .then(b.size.bytes.cmp(&a.size.bytes))
            });
            let (unknown, data, repos) = input.measure(deadline);
            StorageReport {
                measured_at,
                timed_out: Instant::now() >= deadline,
                jobs: rows,
                unknown,
                data,
                repos,
                cleanup: None,
            }
        })
        .await
        .map_err(|e| ActionError {
            code: "internal",
            message: e.to_string(),
        })?;
        Ok(report)
    }
}

impl Daemon {
    /// Delete an ended job altogether (S1): its worktree if still there, its
    /// actor, its store row (events, notes, approvals) and its chat and
    /// action logs. The branch, the work log and budgets are kept.
    pub async fn delete_job(&self, who: &str) -> Result<(), ActionError> {
        let job = self.action(who, UserAction::Get).await?;
        if !ended(job.status) {
            return Err(ActionError {
                code: "not_allowed",
                message: format!(
                    "{} is {}: only a done or cancelled job can be deleted",
                    job.name, job.status
                ),
            });
        }
        if job.worktree_removed_at.is_none() && job.workdir.is_some() {
            self.action(&job.id, UserAction::RemoveWorktree).await?;
        }
        // The actor stops before the row goes, or it would save it again.
        self.sup.forget(&job.id).await?;
        self.store
            .delete_job(&job.id)
            .await
            .map_err(crate::agents::store)?;
        for dir in [
            self.paths.chat_dir(&job.id),
            self.paths.root.join("action-logs").join(&job.id),
        ] {
            if let Err(e) = std::fs::remove_dir_all(&dir)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(job = %job.name, path = %dir.display(), error = %e, "removing a deleted job's logs failed");
            }
        }
        let _ = self.hub.send(Change::JobDeleted { job_id: job.id });
        Ok(())
    }
}

/// What the blocking part of the report needs.
struct Walk {
    root: PathBuf,
    db: PathBuf,
    backups: PathBuf,
    workspace: PathBuf,
    workdirs: Vec<String>,
}

impl Walk {
    fn measure(&self, deadline: Instant) -> (Vec<UnknownFolder>, DataUse, FolderUse) {
        let unknown = self.unknown(deadline);
        let sidecar = |ext: &str| {
            let mut s = self.db.clone().into_os_string();
            s.push(ext);
            PathBuf::from(s)
        };
        let db_files = [self.db.clone(), sidecar("-wal"), sidecar("-shm")];
        let database = db_files
            .iter()
            .fold(Size::default(), |acc, f| add(acc, dir_size(f, deadline)));
        let chat_dir = self.root.join("chat");
        let logs_dir = self.root.join("action-logs");
        let mut skip: Vec<&Path> = db_files.iter().map(PathBuf::as_path).collect();
        skip.extend([
            chat_dir.as_path(),
            logs_dir.as_path(),
            self.backups.as_path(),
            self.workspace.as_path(),
        ]);
        let data = DataUse {
            root: self.root.to_string_lossy().into_owned(),
            database,
            backups: dir_size(&self.backups, deadline),
            chat: dir_size(&chat_dir, deadline),
            action_logs: dir_size(&logs_dir, deadline),
            other: dir_size_except(&self.root, &skip, deadline),
        };
        let clones = self.workspace.join("repos");
        let repos = FolderUse {
            path: clones.to_string_lossy().into_owned(),
            size: dir_size(&clones, deadline),
        };
        (unknown, data, repos)
    }

    /// Folders exactly two levels under the worktrees folder that match no
    /// job's worktree (R9). Symbolic links are left out.
    fn unknown(&self, deadline: Instant) -> Vec<UnknownFolder> {
        let Ok(base) = self.workspace.join("worktrees").canonicalize() else {
            return Vec::new();
        };
        let known: Vec<PathBuf> = self
            .workdirs
            .iter()
            .filter_map(|w| Path::new(w).canonicalize().ok())
            .collect();
        let mut out = Vec::new();
        for repo in sub_dirs(&base) {
            let repo_name = repo
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            for folder in sub_dirs(&repo) {
                if known.contains(&folder) {
                    continue;
                }
                out.push(UnknownFolder {
                    repo: repo_name.clone(),
                    path: folder.to_string_lossy().into_owned(),
                    size: dir_size(&folder, deadline),
                });
            }
        }
        out.sort_by_key(|f| std::cmp::Reverse(f.size.bytes));
        out
    }
}

/// The directories directly in `dir` (not symbolic links), sorted.
fn sub_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

fn add(a: Size, b: Size) -> Size {
    Size {
        bytes: a.bytes + b.bytes,
        partial: a.partial || b.partial,
    }
}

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
