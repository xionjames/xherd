//! Integration tests with real git in temporary folders.

use std::path::Path;

use xherd_git::{ChangeKind, Git};

async fn init_repo(dir: &Path) -> Git {
    let g = Git::default();
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["config", "commit.gpgsign", "false"],
    ] {
        g.run(dir, args).await.unwrap();
    }
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    g.run(dir, &["add", "."]).await.unwrap();
    g.run(dir, &["commit", "--quiet", "-m", "init"])
        .await
        .unwrap();
    g
}

#[tokio::test]
async fn worktree_lifecycle_diff_and_commits() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let g = init_repo(&repo).await;
    assert!(g.is_repo(&repo).await);
    assert!(!g.is_repo(d.path()).await);

    let wt = d.path().join("SC-1");
    g.worktree_add(&repo, &wt, "SC-1", "main").await.unwrap();
    assert!(g.branch_exists(&repo, "SC-1").await);
    assert_eq!(g.current_branch(&wt).await.as_deref(), Some("SC-1"));
    // --no-track: no upstream configured.
    assert!(
        g.run(&wt, &["rev-parse", "--abbrev-ref", "@{u}"])
            .await
            .is_err()
    );

    let list = g.worktree_list(&repo).await.unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().any(|w| w.branch.as_deref() == Some("SC-1")));

    std::fs::write(wt.join("a.txt"), "two\n").unwrap();
    std::fs::write(wt.join("b.txt"), "new\n").unwrap();
    let diff = g.diff(&wt, Some("main"), &["a.txt"]).await.unwrap();
    assert!(diff.contains("+two"));
    assert_eq!(
        g.changed_files(&wt, "main").await.unwrap(),
        vec!["a.txt", "b.txt"]
    );

    g.run(&wt, &["add", "a.txt"]).await.unwrap();
    g.run(&wt, &["commit", "--quiet", "-m", "change a"])
        .await
        .unwrap();
    let sha = g.rev_parse(&wt, "HEAD").await.unwrap();
    assert_eq!(g.commit_files(&wt, &sha).await.unwrap(), vec!["a.txt"]);
    assert!(g.is_ancestor(&wt, &sha, "SC-1").await);
    assert!(!g.is_ancestor(&repo, &sha, "main").await);
    assert_eq!(g.count_commits(&repo, "SC-1", "main").await.unwrap(), 1);

    let bundle = d.path().join("SC-1.bundle");
    g.bundle_create(&repo, &bundle, "SC-1", Some("main"))
        .await
        .unwrap();
    g.bundle_verify(&repo, &bundle).await.unwrap();

    g.worktree_remove(&repo, &wt, true).await.unwrap();
    assert!(!wt.exists());
    assert!(g.branch_exists(&repo, "SC-1").await, "branch is kept");
}

#[tokio::test]
async fn excludes_are_shared_and_not_duplicated() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let g = init_repo(&repo).await;
    let wt = d.path().join("SC-2");
    g.worktree_add(&repo, &wt, "SC-2", "main").await.unwrap();

    g.add_excludes(&wt, &[".xherd/", ".claude/settings.local.json"])
        .await
        .unwrap();
    g.add_excludes(&wt, &[".xherd/"]).await.unwrap();
    let ex = std::fs::read_to_string(repo.join(".git/info/exclude")).unwrap();
    assert_eq!(ex.matches(".xherd/").count(), 1);

    std::fs::create_dir(wt.join(".xherd")).unwrap();
    std::fs::write(wt.join(".xherd/agent.json"), "{}").unwrap();
    assert!(g.changed_files(&wt, "main").await.unwrap().is_empty());
}

#[tokio::test]
async fn merges_cleanly_tells_conflicts_apart() {
    let d = tempfile::tempdir().unwrap();
    let g = init_repo(d.path()).await;
    let dir = d.path();
    let commit = |branch: &'static str, file: &'static str, text: &'static str| {
        let g = g.clone();
        async move {
            g.run(dir, &["checkout", "--quiet", branch]).await.unwrap();
            std::fs::write(dir.join(file), text).unwrap();
            g.run(dir, &["commit", "--quiet", "-am", "x"])
                .await
                .unwrap();
        }
    };
    g.run(dir, &["branch", "clean"]).await.unwrap();
    g.run(dir, &["branch", "clash"]).await.unwrap();
    commit("main", "a.txt", "main\n").await;
    commit("clash", "a.txt", "clash\n").await;
    std::fs::write(dir.join("b.txt"), "b\n").unwrap();
    g.run(dir, &["checkout", "--quiet", "clean"]).await.unwrap();
    g.run(dir, &["add", "b.txt"]).await.unwrap();
    g.run(dir, &["commit", "--quiet", "-m", "b"]).await.unwrap();

    assert_eq!(g.merges_cleanly(dir, "main", "clean").await, Some(true));
    assert_eq!(g.merges_cleanly(dir, "main", "clash").await, Some(false));
    assert_eq!(g.merges_cleanly(dir, "main", "no-such").await, None);
    assert_eq!(
        g.run(dir, &["status", "--porcelain"]).await.unwrap(),
        "",
        "nothing in the worktree changed"
    );
}

#[tokio::test]
async fn failures_carry_stderr() {
    let d = tempfile::tempdir().unwrap();
    let g = init_repo(d.path()).await;
    let err = g.rev_parse(d.path(), "no-such-branch").await;
    assert!(err.is_err());
    let err = g
        .run(d.path(), &["checkout", "nope"])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("nope"), "{err}");
}

#[tokio::test]
async fn diff_proposed_covers_new_deleted_and_leaves_the_index_alone() {
    let d = tempfile::tempdir().unwrap();
    let g = init_repo(d.path()).await;
    let dir = d.path();
    std::fs::write(dir.join("b.txt"), "gone\n").unwrap();
    std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
    g.run(dir, &["add", "."]).await.unwrap();
    g.run(dir, &["commit", "--quiet", "-m", "b"]).await.unwrap();

    std::fs::write(dir.join("a.txt"), "two\n").unwrap();
    std::fs::remove_file(dir.join("b.txt")).unwrap();
    std::fs::write(dir.join("new [1].txt"), "fresh\n").unwrap();
    std::fs::write(dir.join("x.log"), "ignored but proposed\n").unwrap();
    std::fs::write(dir.join("other.txt"), "not proposed\n").unwrap();
    let files: Vec<String> = ["a.txt", "b.txt", "new [1].txt", "x.log", "missing.txt"]
        .map(String::from)
        .to_vec();
    let diff = g.diff_proposed(dir, &files).await.unwrap();
    assert!(diff.contains("+two"), "{diff}");
    assert!(
        diff.contains("deleted file mode") && diff.contains("-gone"),
        "{diff}"
    );
    assert!(diff.contains("+fresh"), "{diff}");
    assert!(diff.contains("+ignored but proposed"), "{diff}");
    assert!(!diff.contains("not proposed"), "{diff}");
    assert!(!diff.contains("missing.txt"), "{diff}");

    // The worktree's own index is untouched.
    assert_eq!(
        g.run(dir, &["diff", "--cached", "--name-only"])
            .await
            .unwrap(),
        ""
    );
    assert_eq!(g.diff_proposed(dir, &[]).await.unwrap(), "");
    assert_eq!(
        g.diff_proposed(dir, &["missing.txt".into()]).await.unwrap(),
        ""
    );
}

#[tokio::test]
async fn diff_proposed_leaves_out_files_over_the_limit() {
    let d = tempfile::tempdir().unwrap();
    let g = init_repo(d.path()).await;
    let dir = d.path();
    std::fs::write(dir.join("small.txt"), "shown\n").unwrap();
    // A heap dump: sparse, so it takes no disk, but reading it would be slow.
    std::fs::File::create(dir.join("java.hprof"))
        .unwrap()
        .set_len(6 << 30)
        .unwrap();
    let files: Vec<String> = ["java.hprof", "small.txt"].map(String::from).to_vec();
    let diff = g.diff_proposed(dir, &files).await.unwrap();
    assert!(diff.contains("+shown"), "{diff}");
    assert!(
        diff.ends_with(
            "diff --git a/java.hprof b/java.hprof\n\
             Not shown: java.hprof is 6.0 GiB, over the 8.0 MiB limit\n"
        ),
        "{diff}"
    );
    assert!(diff.contains(xherd_git::TOO_LARGE));
    // Only the large file: no git call stages anything.
    let only = g.diff_proposed(dir, &files[..1]).await.unwrap();
    assert!(only.starts_with("diff --git a/java.hprof"), "{only}");
}

#[tokio::test]
async fn diff_proposed_names_only_the_file_whose_diff_is_cut() {
    let d = tempfile::tempdir().unwrap();
    let g = init_repo(d.path()).await;
    let dir = d.path();
    // About 5.5 MiB of diff: over the 4 MiB output cap, under the file limit.
    let line = "a line of text that is long enough to add up quickly\n";
    std::fs::write(dir.join("big.txt"), line.repeat(100_000)).unwrap();
    std::fs::write(dir.join("small.txt"), "shown\n").unwrap();
    let files: Vec<String> = ["big.txt", "small.txt"].map(String::from).to_vec();
    let diff = g.diff_proposed(dir, &files).await.unwrap();
    assert!(diff.contains("+shown"), "{diff}");
    assert!(
        diff.contains("Not shown: big.txt: its diff is over the 4.0 MiB limit\n"),
        "{diff}"
    );
    assert!(
        !diff.contains("+a line of text"),
        "the cut file leaks: {diff}"
    );
}

#[tokio::test]
async fn clone_and_branches() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    std::fs::create_dir(&src).unwrap();
    let g = init_repo(&src).await;
    g.run(&src, &["branch", "dev"]).await.unwrap();

    let dest = d.path().join("clone");
    g.clone_repo(&src.to_string_lossy(), &dest).await.unwrap();
    assert!(g.is_repo(&dest).await);
    let mut b = g.branches(&dest).await.unwrap();
    b.sort();
    assert_eq!(b, ["main", "origin/dev", "origin/main"]);
    assert_eq!(
        g.remote_default_branch(&dest, "origin").await.as_deref(),
        Some("origin/main")
    );
    g.fetch(&dest, "origin").await.unwrap();
    // Cloning onto an existing repository fails and leaves it alone.
    assert!(g.clone_repo(&src.to_string_lossy(), &dest).await.is_err());
    assert!(g.is_repo(&dest).await);
}

/// A source repo and a clone of it, the source one commit ahead and the
/// clone's `origin/main` already fetched.
async fn clone_behind(d: &Path) -> (Git, std::path::PathBuf, std::path::PathBuf) {
    let src = d.join("src");
    std::fs::create_dir(&src).unwrap();
    let g = init_repo(&src).await;
    let dest = d.join("clone");
    g.clone_repo(&src.to_string_lossy(), &dest).await.unwrap();
    for args in [
        &["config", "user.email", "t@example.com"][..],
        &["config", "user.name", "t"],
        &["config", "commit.gpgsign", "false"],
    ] {
        g.run(&dest, args).await.unwrap();
    }
    std::fs::write(src.join("a.txt"), "two\n").unwrap();
    g.run(&src, &["commit", "--quiet", "-am", "two"])
        .await
        .unwrap();
    g.fetch(&dest, "origin").await.unwrap();
    (g, src, dest)
}

#[tokio::test]
async fn has_remote_tells_origin_apart() {
    let d = tempfile::tempdir().unwrap();
    let (g, src, dest) = clone_behind(d.path()).await;
    assert!(g.has_remote(&dest, "origin").await);
    assert!(!g.has_remote(&dest, "upstream").await);
    assert!(!g.has_remote(&src, "origin").await);
}

#[tokio::test]
async fn fast_forward_branch_moves_a_branch_that_is_behind() {
    let d = tempfile::tempdir().unwrap();
    let (g, _src, dest) = clone_behind(d.path()).await;
    let target = g.rev_parse(&dest, "origin/main").await.unwrap();

    // Not checked out: the ref moves.
    g.run(&dest, &["checkout", "--quiet", "-b", "other"])
        .await
        .unwrap();
    g.fast_forward_branch(&dest, "main", "origin/main")
        .await
        .unwrap();
    assert_eq!(g.rev_parse(&dest, "main").await.unwrap(), target);

    // Checked out: the working tree follows.
    g.run(&dest, &["checkout", "--quiet", "main"])
        .await
        .unwrap();
    g.run(&dest, &["reset", "--quiet", "--hard", "HEAD~1"])
        .await
        .unwrap();
    g.fast_forward_branch(&dest, "main", "origin/main")
        .await
        .unwrap();
    assert_eq!(g.rev_parse(&dest, "main").await.unwrap(), target);
    assert_eq!(
        std::fs::read_to_string(dest.join("a.txt")).unwrap(),
        "two\n"
    );
}

#[tokio::test]
async fn fast_forward_branch_refuses_diverged_and_dirty() {
    let d = tempfile::tempdir().unwrap();
    let (g, _src, dest) = clone_behind(d.path()).await;

    // Diverged: a local commit the remote lacks.
    std::fs::write(dest.join("b.txt"), "local\n").unwrap();
    g.run(&dest, &["add", "b.txt"]).await.unwrap();
    g.run(&dest, &["commit", "--quiet", "-m", "local"])
        .await
        .unwrap();
    let before = g.rev_parse(&dest, "main").await.unwrap();
    assert!(
        g.fast_forward_branch(&dest, "main", "origin/main")
            .await
            .is_err()
    );
    g.run(&dest, &["checkout", "--quiet", "-b", "other"])
        .await
        .unwrap();
    assert!(
        g.fast_forward_branch(&dest, "main", "origin/main")
            .await
            .is_err()
    );
    assert_eq!(g.rev_parse(&dest, "main").await.unwrap(), before);

    // Dirty: an uncommitted change the update would overwrite.
    g.run(&dest, &["checkout", "--quiet", "main"])
        .await
        .unwrap();
    g.run(&dest, &["reset", "--quiet", "--hard", "HEAD~1"])
        .await
        .unwrap();
    std::fs::write(dest.join("a.txt"), "mine\n").unwrap();
    let before = g.rev_parse(&dest, "main").await.unwrap();
    assert!(
        g.fast_forward_branch(&dest, "main", "origin/main")
            .await
            .is_err()
    );
    assert_eq!(g.rev_parse(&dest, "main").await.unwrap(), before);
    assert_eq!(
        std::fs::read_to_string(dest.join("a.txt")).unwrap(),
        "mine\n"
    );
}

#[tokio::test]
async fn commit_paths_takes_exactly_the_given_files() {
    let d = tempfile::tempdir().unwrap();
    let g = init_repo(d.path()).await;
    std::fs::write(d.path().join("keep.txt"), "k\n").unwrap();
    g.run(d.path(), &["add", "keep.txt"]).await.unwrap();
    g.run(d.path(), &["commit", "--quiet", "-m", "keep"])
        .await
        .unwrap();
    // changed, new, deleted: all proposed; `other.txt` is staged but not.
    std::fs::write(d.path().join("a.txt"), "two\n").unwrap();
    std::fs::write(d.path().join("new.txt"), "n\n").unwrap();
    std::fs::remove_file(d.path().join("keep.txt")).unwrap();
    std::fs::write(d.path().join("other.txt"), "o\n").unwrap();
    g.run(d.path(), &["add", "other.txt"]).await.unwrap();

    let files = ["a.txt", "new.txt", "keep.txt"].map(String::from);
    let sha = g
        .commit_paths(d.path(), &files, "Subject\n\nBody line")
        .await
        .unwrap();
    assert_eq!(g.rev_parse(d.path(), "HEAD").await.unwrap(), sha);
    let mut got = g.commit_files(d.path(), &sha).await.unwrap();
    got.sort();
    assert_eq!(got, ["a.txt", "keep.txt", "new.txt"]);
    let msg = g
        .run(d.path(), &["log", "-1", "--format=%B"])
        .await
        .unwrap();
    assert_eq!(msg, "Subject\n\nBody line");
    // The unrelated staged file is still staged, not committed.
    let staged = g
        .run(d.path(), &["diff", "--cached", "--name-only"])
        .await
        .unwrap();
    assert_eq!(staged, "other.txt");

    // A failing hook is an error carrying its output; nothing is committed.
    let hook = d.path().join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho 'nope: formatter' >&2\nexit 1\n").unwrap();
    std::process::Command::new("chmod")
        .arg("+x")
        .arg(&hook)
        .status()
        .unwrap();
    std::fs::write(d.path().join("a.txt"), "three\n").unwrap();
    let e = g
        .commit_paths(d.path(), &["a.txt".to_string()], "x")
        .await
        .unwrap_err();
    assert!(e.to_string().contains("nope: formatter"), "{e}");
    assert_eq!(g.rev_parse(d.path(), "HEAD").await.unwrap(), sha);
}

#[tokio::test]
async fn status_lists_every_change_from_head() {
    let d = tempfile::tempdir().unwrap();
    let g = init_repo(d.path()).await;
    for f in ["gone.txt", "old.txt", "cached.txt"] {
        std::fs::write(d.path().join(f), format!("{f}\n")).unwrap();
    }
    g.run(d.path(), &["add", "."]).await.unwrap();
    g.run(d.path(), &["commit", "--quiet", "-m", "more"])
        .await
        .unwrap();
    assert!(g.status(d.path()).await.unwrap().is_empty());

    std::fs::write(d.path().join("a.txt"), "two\n").unwrap();
    std::fs::remove_file(d.path().join("gone.txt")).unwrap();
    g.run(d.path(), &["mv", "old.txt", "new name.txt"])
        .await
        .unwrap();
    g.run(d.path(), &["rm", "--quiet", "--cached", "cached.txt"])
        .await
        .unwrap();
    std::fs::create_dir(d.path().join("dir")).unwrap();
    std::fs::write(d.path().join("dir/ü.txt"), "u\n").unwrap();
    // Added to the index, then removed again: nothing differs from HEAD.
    std::fs::write(d.path().join("tmp.txt"), "t\n").unwrap();
    g.run(d.path(), &["add", "tmp.txt"]).await.unwrap();
    std::fs::remove_file(d.path().join("tmp.txt")).unwrap();

    let got: Vec<(String, ChangeKind, bool)> = g
        .status(d.path())
        .await
        .unwrap()
        .into_iter()
        .map(|e| (e.path, e.kind, e.staged))
        .collect();
    let want = [
        ("a.txt", ChangeKind::Modified, false),
        ("cached.txt", ChangeKind::Modified, true),
        ("dir/ü.txt", ChangeKind::Added, false),
        ("gone.txt", ChangeKind::Deleted, false),
        ("new name.txt", ChangeKind::Added, true),
        ("old.txt", ChangeKind::Deleted, true),
    ]
    .map(|(p, k, s)| (p.to_string(), k, s));
    assert_eq!(got, want);
}

#[tokio::test]
async fn status_marks_conflicts() {
    let d = tempfile::tempdir().unwrap();
    let g = conflicted_merge(d.path()).await;
    let got = g.status(d.path()).await.unwrap();
    let a = got.iter().find(|e| e.path == "a.txt").unwrap();
    assert_eq!(a.kind, ChangeKind::Conflicted);
    let b = got.iter().find(|e| e.path == "b.txt").unwrap();
    assert_eq!((b.kind, b.staged), (ChangeKind::Added, true));
}

#[tokio::test]
async fn commit_paths_takes_a_staged_rename() {
    let d = tempfile::tempdir().unwrap();
    let g = init_repo(d.path()).await;
    g.run(d.path(), &["mv", "a.txt", "b.txt"]).await.unwrap();
    let files = ["a.txt", "b.txt"].map(String::from);
    g.commit_paths(d.path(), &files, "Rename").await.unwrap();
    assert!(g.status(d.path()).await.unwrap().is_empty());

    // Only the removal: there is nothing left to add.
    g.run(d.path(), &["rm", "--quiet", "b.txt"]).await.unwrap();
    std::fs::write(d.path().join("other.txt"), "o\n").unwrap();
    let sha = g
        .commit_paths(d.path(), &["b.txt".to_string()], "Remove")
        .await
        .unwrap();
    assert_eq!(g.commit_files(d.path(), &sha).await.unwrap(), ["b.txt"]);
    let left = g.status(d.path()).await.unwrap();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[tokio::test]
async fn commit_paths_makes_the_root_commit() {
    let d = tempfile::tempdir().unwrap();
    let g = Git::default();
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["config", "commit.gpgsign", "false"],
    ] {
        g.run(d.path(), args).await.unwrap();
    }
    std::fs::write(d.path().join("a.txt"), "one\n").unwrap();
    let sha = g
        .commit_paths(d.path(), &["a.txt".to_string()], "First")
        .await
        .unwrap();
    assert_eq!(g.commit_files(d.path(), &sha).await.unwrap(), ["a.txt"]);
}

/// A repo on `main` with a branch `side` whose `a.txt` conflicts with main's,
/// and `side` checked out in the middle of `git merge main` (conflict in a.txt).
async fn conflicted_merge(dir: &Path) -> Git {
    let g = init_repo(dir).await;
    g.run(dir, &["checkout", "--quiet", "-b", "side"])
        .await
        .unwrap();
    std::fs::write(dir.join("a.txt"), "side\n").unwrap();
    g.run(dir, &["commit", "--quiet", "-am", "side"])
        .await
        .unwrap();
    g.run(dir, &["checkout", "--quiet", "main"]).await.unwrap();
    std::fs::write(dir.join("a.txt"), "main\n").unwrap();
    std::fs::write(dir.join("b.txt"), "from main\n").unwrap();
    g.run(dir, &["add", "."]).await.unwrap();
    g.run(dir, &["commit", "--quiet", "-m", "main"])
        .await
        .unwrap();
    g.run(dir, &["checkout", "--quiet", "side"]).await.unwrap();
    assert!(!g.merge_in_progress(dir).await);
    assert!(g.run(dir, &["merge", "main"]).await.is_err());
    assert!(g.merge_in_progress(dir).await);
    g
}

#[tokio::test]
async fn commit_paths_commits_a_resolved_merge() {
    let d = tempfile::tempdir().unwrap();
    let g = conflicted_merge(d.path()).await;
    std::fs::write(d.path().join("a.txt"), "both\n").unwrap();
    let files = ["a.txt", "b.txt"].map(String::from);
    let sha = g
        .commit_paths(d.path(), &files, "Merge main")
        .await
        .unwrap();
    assert!(!g.merge_in_progress(d.path()).await);
    let parents = g
        .run(d.path(), &["log", "-1", "--format=%P", &sha])
        .await
        .unwrap();
    assert_eq!(parents.split(' ').count(), 2, "{parents}");
    let msg = g
        .run(d.path(), &["log", "-1", "--format=%B"])
        .await
        .unwrap();
    assert_eq!(msg, "Merge main");
    // What the merge brought into the branch, so `commit done` can match it.
    let mut got = g.commit_files(d.path(), &sha).await.unwrap();
    got.sort();
    assert_eq!(got, files);
}

#[tokio::test]
async fn a_merge_with_a_non_ascii_file_name_commits() {
    let d = tempfile::tempdir().unwrap();
    let g = conflicted_merge(d.path()).await;
    g.run(d.path(), &["merge", "--abort"]).await.unwrap();
    g.run(d.path(), &["checkout", "--quiet", "main"])
        .await
        .unwrap();
    std::fs::write(d.path().join("ü n.txt"), "u\n").unwrap();
    g.run(d.path(), &["add", "."]).await.unwrap();
    g.run(d.path(), &["commit", "--quiet", "-m", "u"])
        .await
        .unwrap();
    g.run(d.path(), &["checkout", "--quiet", "side"])
        .await
        .unwrap();
    assert!(g.run(d.path(), &["merge", "main"]).await.is_err());
    std::fs::write(d.path().join("a.txt"), "both\n").unwrap();
    let files = ["a.txt", "b.txt", "ü n.txt"].map(String::from);
    let sha = g
        .commit_paths(d.path(), &files, "Merge main")
        .await
        .unwrap();
    let mut got = g.commit_files(d.path(), &sha).await.unwrap();
    got.sort();
    assert_eq!(got, files);
}

#[tokio::test]
async fn commit_paths_refuses_an_unresolved_or_wider_merge() {
    let d = tempfile::tempdir().unwrap();
    let g = conflicted_merge(d.path()).await;
    let head = g.rev_parse(d.path(), "HEAD").await.unwrap();

    // a.txt still conflicted and not proposed.
    let e = g
        .commit_paths(d.path(), &["b.txt".to_string()], "m")
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "unresolved conflicts in a.txt");

    // Resolved, but the merge also brings b.txt, which is not proposed.
    std::fs::write(d.path().join("a.txt"), "both\n").unwrap();
    let e = g
        .commit_paths(d.path(), &["a.txt".to_string()], "m")
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "the merge also changes b.txt: propose them too"
    );
    assert_eq!(g.rev_parse(d.path(), "HEAD").await.unwrap(), head);
    assert!(g.merge_in_progress(d.path()).await);
}

#[tokio::test]
async fn fetch_shallow_takes_a_branch_a_sha_or_head_without_history() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let g = init_repo(&repo).await;
    let first = g.rev_parse(&repo, "HEAD").await.unwrap();
    g.run(&repo, &["checkout", "--quiet", "-b", "dev"])
        .await
        .unwrap();
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();
    g.run(&repo, &["commit", "--quiet", "-am", "second"])
        .await
        .unwrap();
    let second = g.rev_parse(&repo, "HEAD").await.unwrap();
    g.run(&repo, &["checkout", "--quiet", "main"])
        .await
        .unwrap();
    let url = repo.to_string_lossy().to_string();

    let head = d.path().join("head");
    assert_eq!(g.fetch_shallow(&url, None, &head).await.unwrap(), first);
    assert_eq!(
        std::fs::read_to_string(head.join("a.txt")).unwrap(),
        "one\n"
    );

    let by_branch = d.path().join("branch");
    let sha = g
        .fetch_shallow(&url, Some("dev"), &by_branch)
        .await
        .unwrap();
    assert_eq!(sha, second);
    assert_eq!(
        std::fs::read_to_string(by_branch.join("a.txt")).unwrap(),
        "two\n"
    );
    assert_eq!(
        g.run(&by_branch, &["rev-list", "--count", "HEAD"])
            .await
            .unwrap(),
        "1",
        "no history"
    );

    let by_sha = d.path().join("sha");
    assert_eq!(
        g.fetch_shallow(&url, Some(&second), &by_sha).await.unwrap(),
        second
    );

    let bad = d.path().join("bad");
    assert!(g.fetch_shallow(&url, Some("nope"), &bad).await.is_err());
    assert!(
        g.fetch_shallow(&url, Some("--upload-pack=x"), &d.path().join("opt"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn diff_files_shows_a_change_and_is_empty_when_equal() {
    let d = tempfile::tempdir().unwrap();
    let g = Git::default();
    let (a, b, c) = (d.path().join("a"), d.path().join("b"), d.path().join("c"));
    std::fs::write(&a, "x\ny\n").unwrap();
    std::fs::write(&b, "x\nz\n").unwrap();
    std::fs::write(&c, "x\ny\n").unwrap();
    let diff = g.diff_files(&a, &b).await.unwrap();
    assert!(diff.contains("-y") && diff.contains("+z"), "{diff}");
    assert_eq!(g.diff_files(&a, &c).await.unwrap(), "");
    let gone = g.diff_files(&a, &d.path().join("missing")).await.unwrap();
    assert!(gone.contains("-x"), "a missing file is empty: {gone}");
}

async fn config_identity(g: &Git, dir: &Path) {
    for args in [
        &["config", "user.email", "t@example.com"][..],
        &["config", "user.name", "t"],
        &["config", "commit.gpgsign", "false"],
    ] {
        g.run(dir, args).await.unwrap();
    }
}

#[tokio::test]
async fn init_and_empty_commit_give_one_commit_on_the_branch() {
    let d = tempfile::tempdir().unwrap();
    let g = Git::default();
    g.init(d.path(), "main").await.unwrap();
    config_identity(&g, d.path()).await;
    assert!(g.rev_parse(d.path(), "HEAD").await.is_err(), "no HEAD yet");
    let sha = g.commit_empty(d.path(), "Start the project").await.unwrap();
    assert_eq!(g.rev_parse(d.path(), "main").await.unwrap(), sha);
    assert_eq!(g.current_branch(d.path()).await.as_deref(), Some("main"));
    assert_eq!(
        g.run(d.path(), &["rev-list", "--count", "HEAD"])
            .await
            .unwrap(),
        "1"
    );
}

#[tokio::test]
async fn remote_add_remove_and_push_never_forces() {
    let d = tempfile::tempdir().unwrap();
    let g = Git::default();
    let bare = d.path().join("bare.git");
    std::fs::create_dir(&bare).unwrap();
    g.run(&bare, &["init", "--quiet", "--bare", "-b", "main"])
        .await
        .unwrap();
    let repo = d.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    g.init(&repo, "main").await.unwrap();
    config_identity(&g, &repo).await;
    let sha = g.commit_empty(&repo, "one").await.unwrap();
    let url = bare.to_string_lossy().to_string();

    assert!(g.remote_add(&repo, "origin", "--bad").await.is_err());
    g.remote_add(&repo, "origin", &url).await.unwrap();
    assert!(g.has_remote(&repo, "origin").await);
    g.push_branch(&repo, "origin", "main").await.unwrap();
    assert_eq!(g.rev_parse(&bare, "main").await.unwrap(), sha);

    // Another repository with its own history: refused, nothing overwritten.
    let other = d.path().join("other");
    std::fs::create_dir(&other).unwrap();
    g.init(&other, "main").await.unwrap();
    config_identity(&g, &other).await;
    g.commit_empty(&other, "unrelated").await.unwrap();
    g.remote_add(&other, "origin", &url).await.unwrap();
    assert!(g.push_branch(&other, "origin", "main").await.is_err());
    assert_eq!(g.rev_parse(&bare, "main").await.unwrap(), sha);

    g.remote_remove(&other, "origin").await.unwrap();
    assert!(!g.has_remote(&other, "origin").await);
}

#[tokio::test]
async fn merge_branch_fast_forwards_merges_and_aborts_a_conflict() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let g = init_repo(&repo).await;

    // Fast-forward.
    g.run(&repo, &["checkout", "--quiet", "-b", "ff"])
        .await
        .unwrap();
    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    g.run(&repo, &["add", "."]).await.unwrap();
    g.run(&repo, &["commit", "--quiet", "-m", "b"])
        .await
        .unwrap();
    let tip = g.rev_parse(&repo, "ff").await.unwrap();
    g.run(&repo, &["checkout", "--quiet", "main"])
        .await
        .unwrap();
    g.merge_branch(&repo, "ff").await.unwrap();
    assert_eq!(g.rev_parse(&repo, "HEAD").await.unwrap(), tip);

    // Diverged without conflict: a merge commit.
    g.run(&repo, &["checkout", "--quiet", "-b", "side"])
        .await
        .unwrap();
    std::fs::write(repo.join("c.txt"), "c\n").unwrap();
    g.run(&repo, &["add", "."]).await.unwrap();
    g.run(&repo, &["commit", "--quiet", "-m", "c"])
        .await
        .unwrap();
    g.run(&repo, &["checkout", "--quiet", "main"])
        .await
        .unwrap();
    std::fs::write(repo.join("d.txt"), "d\n").unwrap();
    g.run(&repo, &["add", "."]).await.unwrap();
    g.run(&repo, &["commit", "--quiet", "-m", "d"])
        .await
        .unwrap();
    g.merge_branch(&repo, "side").await.unwrap();
    assert!(
        g.run(&repo, &["rev-parse", "-q", "--verify", "HEAD^2"])
            .await
            .is_ok()
    );

    // Conflict: aborted, tree and HEAD unchanged.
    g.run(&repo, &["checkout", "--quiet", "-b", "clash"])
        .await
        .unwrap();
    std::fs::write(repo.join("a.txt"), "clash\n").unwrap();
    g.run(&repo, &["commit", "--quiet", "-am", "clash"])
        .await
        .unwrap();
    g.run(&repo, &["checkout", "--quiet", "main"])
        .await
        .unwrap();
    std::fs::write(repo.join("a.txt"), "main\n").unwrap();
    g.run(&repo, &["commit", "--quiet", "-am", "main a"])
        .await
        .unwrap();
    let head = g.rev_parse(&repo, "HEAD").await.unwrap();
    assert!(g.merge_branch(&repo, "clash").await.is_err());
    assert_eq!(g.rev_parse(&repo, "HEAD").await.unwrap(), head);
    assert!(!g.merge_in_progress(&repo).await);
    assert!(g.is_clean(&repo).await.unwrap());
    assert_eq!(
        std::fs::read_to_string(repo.join("a.txt")).unwrap(),
        "main\n"
    );
}

#[tokio::test]
async fn blob_at_reads_files_and_tells_other_entries_apart() {
    use xherd_git::BlobAt;

    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let g = init_repo(&repo).await;

    // Bytes that are not UTF-8, one over the 4 MiB exec cap, a symlink,
    // a submodule entry and a directory.
    let binary: Vec<u8> = (0..=255u8).cycle().take(300).collect();
    std::fs::write(repo.join("pic.png"), &binary).unwrap();
    let big: Vec<u8> = (0..5 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(repo.join("big.bin"), &big).unwrap();
    std::os::unix::fs::symlink("a.txt", repo.join("link")).unwrap();
    std::fs::create_dir(repo.join("dir")).unwrap();
    std::fs::write(repo.join("dir/x.txt"), "x").unwrap();
    g.run(&repo, &["add", "."]).await.unwrap();
    let head = g.run(&repo, &["rev-parse", "HEAD"]).await.unwrap();
    g.run(
        &repo,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{head},sub"),
        ],
    )
    .await
    .unwrap();
    g.run(&repo, &["commit", "--quiet", "-m", "more"])
        .await
        .unwrap();

    let limit = 8 * 1024 * 1024;
    assert_eq!(
        g.blob_at(&repo, "HEAD", "nope.png", limit).await.unwrap(),
        BlobAt::Missing
    );
    for p in ["link", "sub", "dir"] {
        assert_eq!(
            g.blob_at(&repo, "HEAD", p, limit).await.unwrap(),
            BlobAt::NotFile,
            "{p}"
        );
    }
    match g.blob_at(&repo, "HEAD", "pic.png", limit).await.unwrap() {
        BlobAt::Found { oid, bytes } => {
            assert_eq!(bytes, binary);
            let want = g.run(&repo, &["rev-parse", "HEAD:pic.png"]).await.unwrap();
            assert_eq!(oid, want);
        }
        other => panic!("{other:?}"),
    }
    match g.blob_at(&repo, "HEAD", "big.bin", limit).await.unwrap() {
        BlobAt::Found { bytes, .. } => assert!(bytes == big),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        g.blob_at(&repo, "HEAD", "big.bin", 1024 * 1024)
            .await
            .unwrap(),
        BlobAt::TooLarge(big.len() as u64)
    );
    // The path is literal: a glob matches nothing.
    assert_eq!(
        g.blob_at(&repo, "HEAD", "*.png", limit).await.unwrap(),
        BlobAt::Missing
    );
}

#[tokio::test]
async fn is_clean_sees_modified_and_untracked_files() {
    let d = tempfile::tempdir().unwrap();
    let g = init_repo(d.path()).await;
    assert!(g.is_clean(d.path()).await.unwrap());
    std::fs::write(d.path().join("new.txt"), "x").unwrap();
    assert!(!g.is_clean(d.path()).await.unwrap());
    std::fs::remove_file(d.path().join("new.txt")).unwrap();
    std::fs::write(d.path().join("a.txt"), "changed\n").unwrap();
    assert!(!g.is_clean(d.path()).await.unwrap());
}

/// Config that hides untracked files must not make their worktree look safe
/// to remove.
#[tokio::test]
async fn is_clean_ignores_config_that_hides_untracked_files() {
    let d = tempfile::tempdir().unwrap();
    let g = init_repo(d.path()).await;
    g.run(d.path(), &["config", "status.showUntrackedFiles", "no"])
        .await
        .unwrap();
    std::fs::write(d.path().join("new.txt"), "x").unwrap();
    assert!(!g.is_clean(d.path()).await.unwrap());
}

#[tokio::test]
async fn run_bytes_keeps_bytes_and_refuses_output_over_the_limit() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let g = init_repo(&repo).await;

    let bytes = vec![0xff, 0x00, 0xfe, 0x89];
    let out = g
        .run_bytes(
            &repo,
            &["hash-object", "--stdin", "-w"],
            1024,
            Some(bytes.clone()),
        )
        .await
        .unwrap();
    let oid = String::from_utf8(out).unwrap().trim().to_string();
    let back = g
        .run_bytes(&repo, &["cat-file", "blob", &oid], 1024, None)
        .await
        .unwrap();
    assert_eq!(back, bytes);
    assert!(
        g.run_bytes(&repo, &["cat-file", "blob", &oid], 3, None)
            .await
            .is_err()
    );
}
