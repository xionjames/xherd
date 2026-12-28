//! Copying a profile's untracked files into a new worktree (R-654).

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::{Git, GitError, Result};

/// The job's excludes file, relative to the worktree.
const EXCLUDES: &str = ".xherd/excludes";
/// In [`EXCLUDES`], the lines after this one are the copied files.
const MARKER: &str = "# xherd: copied files";
/// Cap of a `git ls-files` listing.
const LIST_LIMIT: usize = 64 * 1024 * 1024;

/// What [`Git::copy_untracked`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Copied {
    /// Copied files, relative to the repository root.
    pub files: Vec<String>,
    /// Missing or skipped entries, for the user.
    pub warnings: Vec<String>,
}

impl Git {
    /// Copy `entries` (files or folders, relative to the repository root) from
    /// the checkout `source` to the same paths of `worktree`, and hide them
    /// from git in that worktree only. Tracked files are never written. It
    /// reads and writes as the current user: run it as the agents' user. Safe
    /// to call again.
    pub async fn copy_untracked(
        &self,
        source: &Path,
        worktree: &Path,
        entries: &[String],
    ) -> Result<Copied> {
        let source = real(source)?;
        let worktree = real(worktree)?;
        // Compared without case: macOS would write over `README` as `readme`.
        let mut tracked = HashSet::new();
        for dir in [&source, &worktree] {
            let out = self
                .run_bytes(dir, &["ls-files", "-z"], LIST_LIMIT, None)
                .await?;
            tracked.extend(
                String::from_utf8_lossy(&out)
                    .split('\0')
                    .map(str::to_lowercase),
            );
        }
        // A file where git tracks a folder would replace what is in it.
        let folders: HashSet<String> = tracked
            .iter()
            .flat_map(|f| f.match_indices('/').map(|(i, _)| f[..i].to_string()))
            .collect();
        let global = self.global_excludes(&worktree).await?;

        let entries = entries.to_vec();
        let dest = worktree.clone();
        let plan = blocking(move || {
            let mut plan = Plan {
                source,
                tracked,
                folders,
                files: Vec::new(),
                warnings: Vec::new(),
            };
            for entry in &entries {
                plan.entry(entry)?;
            }
            plan.hide(&dest, &global)?;
            Ok(plan)
        })
        .await?;

        // Before the first file: a copy that fails partway stays hidden.
        self.run(&worktree, &["config", "extensions.worktreeConfig", "true"])
            .await?;
        self.run(
            &worktree,
            &[
                "config",
                "--worktree",
                "core.excludesFile",
                &worktree.join(EXCLUDES).to_string_lossy(),
            ],
        )
        .await?;
        blocking(move || plan.write(&worktree)).await
    }

    /// The text of the excludes file git uses without ours.
    async fn global_excludes(&self, worktree: &Path) -> Result<String> {
        let configured = self
            .run(
                worktree,
                &[
                    "config",
                    "--type=path",
                    "--show-scope",
                    "--get-all",
                    "core.excludesFile",
                ],
            )
            .await
            .unwrap_or_default() // exit 1: the key is not set
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .rfind(|(scope, _)| *scope != "worktree")
            .map(|(_, v)| worktree.join(v));
        let env = xherd_core::runner::agent_env;
        let file = configured.or_else(|| {
            env("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| env("HOME").map(|h| Path::new(&h).join(".config")))
                .map(|d| d.join("git/ignore"))
        });
        Ok(file
            .and_then(|f| fs::read_to_string(f).ok())
            .unwrap_or_default())
    }
}

/// The files [`Git::copy_untracked`] has copied into `worktree`.
pub fn copied_files(worktree: &Path) -> std::io::Result<Vec<String>> {
    let text = match fs::read_to_string(worktree.join(EXCLUDES)) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    // The last marker: the user's own excludes come first and may hold one.
    let Some((_, ours)) = text.rsplit_once(&format!("{MARKER}\n")) else {
        return Ok(Vec::new());
    };
    Ok(ours.lines().filter_map(unescape).collect())
}

/// An anchored ignore pattern that matches only `path`.
fn escape(path: &str) -> String {
    let mut out = String::from("/");
    for c in path.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ' ') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn unescape(line: &str) -> Option<String> {
    let mut chars = line.strip_prefix('/')?.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' { chars.next()? } else { c });
    }
    Some(out)
}

fn refused(msg: String) -> GitError {
    GitError::Refused(msg)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| refused(format!("copy: {e}")))?
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> GitError + '_ {
    move |e| refused(format!("copy {}: {e}", path.display()))
}

fn real(path: &Path) -> Result<PathBuf> {
    path.canonicalize().map_err(io(path))
}

/// `.git` or `.xherd`, in any case.
fn reserved(name: &std::ffi::OsStr) -> bool {
    name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".xherd")
}

/// Whether the resolved `path` is in the repository at `root` and outside
/// `.git` and `.xherd`.
fn inside(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root)
        .is_ok_and(|rel| !rel.components().any(|c| reserved(c.as_os_str())))
}

struct Plan {
    source: PathBuf,
    /// Lowercased paths git tracks in the source or the worktree.
    tracked: HashSet<String>,
    /// The folders of those paths.
    folders: HashSet<String>,
    /// `(resolved source, path in the repository)`.
    files: Vec<(PathBuf, String)>,
    warnings: Vec<String>,
}

impl Plan {
    /// Collect the files of one entry.
    fn entry(&mut self, entry: &str) -> Result<()> {
        // Profiles are checked when saved; `config.json` can be hand-edited.
        let plain = Path::new(entry)
            .components()
            .all(|c| matches!(c, Component::Normal(n) if !reserved(n)));
        if !plain || entry.is_empty() {
            return Err(refused(format!(
                "copy {entry:?}: a path inside the repository, not into .git or .xherd"
            )));
        }
        let path = self.source.join(entry);
        if !path.exists() {
            self.warnings
                .push(format!("{entry:?} is not in the source checkout"));
            return Ok(());
        }
        let resolved = self.resolve(&path, entry)?;
        let mut skipped = Vec::new();
        if resolved.is_dir() {
            self.dir(&resolved, entry, &mut skipped)?;
        } else {
            self.file(resolved, entry.to_string(), &mut skipped);
        }
        match skipped.as_slice() {
            [] => {}
            [one] => self
                .warnings
                .push(format!("{one:?} is tracked by git: not copied")),
            many => self.warnings.push(format!(
                "{} tracked files in {entry:?} were not copied",
                many.len()
            )),
        }
        Ok(())
    }

    fn resolve(&self, path: &Path, rel: &str) -> Result<PathBuf> {
        let resolved = real(path)?;
        if inside(&self.source, &resolved) {
            Ok(resolved)
        } else {
            Err(refused(format!(
                "copy {rel:?}: it links outside the repository or into .git or .xherd"
            )))
        }
    }

    fn dir(&mut self, dir: &Path, rel: &str, tracked: &mut Vec<String>) -> Result<()> {
        let mut entries = fs::read_dir(dir)
            .and_then(Iterator::collect::<std::io::Result<Vec<_>>>)
            .map_err(io(dir))?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            let name = e.file_name();
            if reserved(&name) {
                continue;
            }
            let Some(name) = name.to_str() else {
                self.warnings.push(format!(
                    "a file in {rel:?} has a name that is not UTF-8: not copied"
                ));
                continue;
            };
            let child = format!("{rel}/{name}");
            let kind = e.file_type().map_err(io(&e.path()))?;
            if kind.is_dir() {
                self.dir(&e.path(), &child, tracked)?;
            } else if kind.is_file() {
                self.file(e.path(), child, tracked);
            } else if kind.is_symlink() && e.path().exists() {
                let target = self.resolve(&e.path(), &child)?;
                if target.is_file() {
                    self.file(target, child, tracked);
                } else {
                    self.warnings
                        .push(format!("{child:?} links to a folder: not copied"));
                }
            } else {
                self.warnings
                    .push(format!("{child:?} is not a file: not copied"));
            }
        }
        Ok(())
    }

    fn file(&mut self, from: PathBuf, rel: String, tracked: &mut Vec<String>) {
        // Itself, or a folder of it that git tracks as a file or a link.
        let lower = rel.to_lowercase();
        let mut ends = lower.match_indices('/').map(|(i, _)| i);
        let under_file = ends.any(|i| self.tracked.contains(&lower[..i]));
        if under_file || self.tracked.contains(&lower) || self.folders.contains(&lower) {
            tracked.push(rel);
        } else if rel.chars().any(char::is_control) {
            // It cannot be written in an excludes file.
            self.warnings
                .push(format!("{rel:?} has a control character: not copied"));
        } else if !from.is_file() {
            self.warnings
                .push(format!("{rel:?} is not a file: not copied"));
        } else {
            self.files.push((from, rel));
        }
    }

    /// Check every destination and write the excludes file.
    fn hide(&mut self, worktree: &Path, global: &str) -> Result<()> {
        self.files.sort_by(|a, b| a.1.cmp(&b.1));
        self.files.dedup_by(|a, b| a.1 == b.1);
        // Writing through a folder link lands on another path than the one
        // checked against git and hidden from it.
        let mut links = Vec::new();
        for (from, rel) in std::mem::take(&mut self.files) {
            check_destination(worktree, &rel)?;
            match linked_folder(worktree, &rel) {
                Some(link) => links.push(link),
                None => self.files.push((from, rel)),
            }
        }
        links.dedup();
        for link in links {
            self.warnings.push(format!(
                "{link:?} is a link in the worktree: nothing was copied into it"
            ));
        }

        // A retry keeps hiding what an earlier attempt left in the worktree.
        let mut hidden = copied_files(worktree).map_err(io(worktree))?;
        hidden.retain(|f| worktree.join(f).symlink_metadata().is_ok());
        hidden.extend(self.files.iter().map(|(_, rel)| rel.clone()));
        hidden.sort();
        hidden.dedup();
        let mut text = global.to_string();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(MARKER);
        text.push('\n');
        for f in &hidden {
            text.push_str(&escape(f));
            text.push('\n');
        }
        let excludes = worktree.join(EXCLUDES);
        check_destination(worktree, EXCLUDES)?;
        fs::create_dir_all(worktree.join(".xherd")).map_err(io(&excludes))?;
        xherd_core::paths::write_atomic(&excludes, text.as_bytes(), Some(0o644))
            .map_err(io(&excludes))
    }

    fn write(self, worktree: &Path) -> Result<Copied> {
        let mut files = Vec::new();
        for (from, rel) in self.files {
            let to = worktree.join(&rel);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(io(parent))?;
            }
            // A read-only file of an earlier attempt cannot be written over.
            match fs::remove_file(&to) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(io(&to)(e)),
                _ => {}
            }
            // `copy` keeps the permission bits.
            fs::copy(&from, &to).map_err(io(&to))?;
            files.push(rel);
        }
        Ok(Copied {
            files,
            warnings: self.warnings,
        })
    }
}

/// The first folder on the way to `rel` in `worktree` that is a symlink.
fn linked_folder(worktree: &Path, rel: &str) -> Option<String> {
    rel.match_indices('/')
        .map(|(i, _)| &rel[..i])
        .find(|dir| worktree.join(dir).is_symlink())
        .map(str::to_string)
}

/// Refuse a destination that a symlink takes outside the worktree, or that is
/// a symlink itself.
fn check_destination(worktree: &Path, rel: &str) -> Result<()> {
    let bad = || {
        refused(format!(
            "copy {rel:?}: the worktree has a link in the way of it"
        ))
    };
    let mut at = worktree.to_path_buf();
    let mut parts = Path::new(rel).components().peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        let Ok(meta) = at.symlink_metadata() else {
            break;
        };
        if meta.is_symlink() {
            let target = at.canonicalize().map_err(|_| bad())?;
            // `.xherd/excludes` itself is ours; nothing else may link there.
            if parts.peek().is_none() || !inside(worktree, &target) {
                return Err(bad());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    struct Repo {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        source: PathBuf,
        worktree: PathBuf,
        git: Git,
    }

    fn put(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn strings(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|s| s.to_string()).collect()
    }

    async fn repo() -> Repo {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let source = root.join("repo");
        let worktree = root.join("wt");
        fs::create_dir(&source).unwrap();
        let git = Git::default();
        git.init(&source, "main").await.unwrap();
        let global = root.join("global-ignore");
        fs::write(&global, "*.swp").unwrap();
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@example.com"),
            ("commit.gpgsign", "false"),
            ("core.excludesFile", global.to_str().unwrap()),
        ] {
            git.run(&source, &["config", k, v]).await.unwrap();
        }
        put(&source, ".gitignore", ".env\n");
        put(&source, "conf/app.yml", "tracked");
        git.run(&source, &["add", "--all"]).await.unwrap();
        git.run(&source, &["commit", "-qm", "first"]).await.unwrap();
        git.add_excludes(&source, &[".xherd/"]).await.unwrap();
        git.run(
            &source,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "job",
                worktree.to_str().unwrap(),
            ],
        )
        .await
        .unwrap();
        Repo {
            _tmp: tmp,
            root,
            source,
            worktree,
            git,
        }
    }

    impl Repo {
        async fn copy(&self, entries: &[&str]) -> Result<Copied> {
            self.git
                .copy_untracked(&self.source, &self.worktree, &strings(entries))
                .await
        }

        async fn status(&self, dir: &Path) -> String {
            self.git
                .run(dir, &["status", "--porcelain", "-uall"])
                .await
                .unwrap()
        }

        fn read(&self, rel: &str) -> String {
            fs::read_to_string(self.worktree.join(rel)).unwrap()
        }
    }

    #[tokio::test]
    async fn copies_untracked_files_and_hides_them_in_this_worktree_only() {
        let r = repo().await;
        put(&r.source, ".env", "secret");
        put(&r.source, "local [1] *.txt ", "odd name");
        put(&r.source, "conf/local.yml", "local");
        put(&r.source, "conf/certs/dev.pem", "pem");
        put(&r.source, "conf/.git/x", "nested");
        put(&r.source, "conf/app.yml", "changed");
        fs::set_permissions(r.source.join(".env"), fs::Permissions::from_mode(0o400)).unwrap();
        let source_status = r.status(&r.source).await;

        let done = r
            .copy(&[".env", "local [1] *.txt ", "conf", "nope"])
            .await
            .unwrap();
        assert_eq!(
            done.files,
            [
                ".env",
                "conf/certs/dev.pem",
                "conf/local.yml",
                "local [1] *.txt "
            ]
        );
        assert_eq!(
            done.warnings,
            [
                "\"conf/app.yml\" is tracked by git: not copied",
                "\"nope\" is not in the source checkout"
            ]
        );
        assert_eq!(r.read(".env"), "secret");
        assert_eq!(r.read("conf/app.yml"), "tracked");
        assert!(!r.worktree.join("conf/.git").exists());
        let mode = fs::metadata(r.worktree.join(".env")).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o400);
        assert_eq!(copied_files(&r.worktree).unwrap(), done.files);

        assert_eq!(r.status(&r.worktree).await, "");
        let others = r
            .git
            .run(&r.worktree, &["ls-files", "--others", "--exclude-standard"])
            .await
            .unwrap();
        assert_eq!(others, "");
        assert_eq!(r.status(&r.source).await, source_status);
        // The user's global excludes still apply in the worktree.
        put(&r.worktree, "a.swp", "");
        assert_eq!(r.status(&r.worktree).await, "");
        // A file the pattern only resembles is not hidden.
        put(&r.worktree, "local 1 x.txt ", "");
        assert!(r.status(&r.worktree).await.contains("local 1 x.txt"));
    }

    #[tokio::test]
    async fn a_retry_overwrites_and_keeps_hiding_earlier_copies() {
        let r = repo().await;
        put(&r.source, ".env", "one");
        put(&r.source, "old.txt", "old");
        fs::set_permissions(r.source.join(".env"), fs::Permissions::from_mode(0o400)).unwrap();
        r.copy(&[".env", "old.txt"]).await.unwrap();
        fs::set_permissions(r.source.join(".env"), fs::Permissions::from_mode(0o600)).unwrap();
        put(&r.source, ".env", "two");

        r.copy(&[".env"]).await.unwrap();
        assert_eq!(r.read(".env"), "two");
        assert_eq!(copied_files(&r.worktree).unwrap(), [".env", "old.txt"]);
        assert_eq!(r.status(&r.worktree).await, "");
        let text = r.read(EXCLUDES);
        assert_eq!(text.matches("*.swp").count(), 1);
    }

    #[tokio::test]
    async fn a_file_tracked_in_the_worktree_is_kept_whatever_its_case() {
        let r = repo().await;
        put(&r.worktree, "local.txt", "of the branch");
        r.git.run(&r.worktree, &["add", "local.txt"]).await.unwrap();
        put(&r.source, "Local.txt", "of the source");

        let done = r.copy(&["Local.txt"]).await.unwrap();
        assert!(done.files.is_empty());
        assert_eq!(
            done.warnings,
            ["\"Local.txt\" is tracked by git: not copied"]
        );
        assert_eq!(r.read("local.txt"), "of the branch");
    }

    #[tokio::test]
    async fn links_inside_are_copied_and_links_outside_refused() {
        let r = repo().await;
        put(&r.root, "outside/secret", "x");
        put(&r.source, "dir/real", "content");
        symlink("real", r.source.join("dir/file-link")).unwrap();
        symlink(".", r.source.join("dir/loop")).unwrap();
        symlink("nowhere", r.source.join("dir/broken")).unwrap();

        let done = r.copy(&["dir"]).await.unwrap();
        assert_eq!(done.files, ["dir/file-link", "dir/real"]);
        assert_eq!(
            done.warnings,
            [
                "\"dir/broken\" is not a file: not copied",
                "\"dir/loop\" links to a folder: not copied"
            ]
        );
        assert!(!r.worktree.join("dir/file-link").is_symlink());

        symlink(r.root.join("outside/secret"), r.source.join("escape")).unwrap();
        symlink(r.source.join(".git/config"), r.source.join("gitconfig")).unwrap();
        for entry in ["escape", "gitconfig", "../outside", ".git/config", "/etc"] {
            assert!(r.copy(&[entry]).await.is_err(), "{entry}");
        }
        assert!(!r.worktree.join("escape").exists());
    }

    #[tokio::test]
    async fn nothing_is_written_through_a_folder_link_of_the_worktree() {
        let r = repo().await;
        symlink("conf", r.source.join("cfg")).unwrap();
        r.git.run(&r.source, &["add", "cfg"]).await.unwrap();
        r.git
            .run(&r.source, &["commit", "-qm", "link"])
            .await
            .unwrap();
        r.git
            .run(&r.worktree, &["merge", "-q", "main"])
            .await
            .unwrap();
        // A link git does not track, such as one a setup command made.
        symlink("conf", r.worktree.join("made")).unwrap();
        put(&r.source, "conf/app.yml", "local edit");
        put(&r.source, "conf/local.yml", "local");
        put(&r.source, "made/x", "x");

        let done = r.copy(&["cfg", "made"]).await.unwrap();
        assert!(done.files.is_empty(), "{:?}", done.files);
        assert_eq!(
            done.warnings,
            [
                "2 tracked files in \"cfg\" were not copied",
                "\"made\" is a link in the worktree: nothing was copied into it"
            ]
        );
        assert_eq!(r.read("conf/app.yml"), "tracked");
        assert!(!r.worktree.join("conf/local.yml").exists());
        assert!(!r.worktree.join("conf/x").exists());
    }

    #[tokio::test]
    async fn a_file_and_a_tracked_folder_of_one_name_are_skipped() {
        let r = repo().await;
        fs::remove_dir_all(r.source.join("conf")).unwrap();
        put(&r.source, "conf", "now a file");

        let done = r.copy(&["conf"]).await.unwrap();
        assert!(done.files.is_empty());
        assert_eq!(done.warnings, ["\"conf\" is tracked by git: not copied"]);
        assert_eq!(r.read("conf/app.yml"), "tracked");
    }

    #[tokio::test]
    async fn a_copy_that_fails_partway_hides_what_it_copied() {
        let r = repo().await;
        put(&r.source, "a.local", "secret");
        put(&r.source, "z.local", "unreadable");
        fs::set_permissions(r.source.join("z.local"), fs::Permissions::from_mode(0o000)).unwrap();

        assert!(r.copy(&["a.local", "z.local"]).await.is_err());
        assert_eq!(r.read("a.local"), "secret");
        assert_eq!(r.status(&r.worktree).await, "");
    }

    #[tokio::test]
    async fn a_link_in_the_worktree_is_not_written_through() {
        let r = repo().await;
        put(&r.root, "outside/keep", "mine");
        put(&r.source, "out/keep", "theirs");
        put(&r.source, "leaf", "theirs");
        symlink(r.root.join("outside"), r.worktree.join("out")).unwrap();
        symlink(r.root.join("outside/keep"), r.worktree.join("leaf")).unwrap();

        for entry in ["out/keep", "leaf"] {
            assert!(r.copy(&[entry]).await.is_err(), "{entry}");
        }
        assert_eq!(
            fs::read_to_string(r.root.join("outside/keep")).unwrap(),
            "mine"
        );
    }
}
