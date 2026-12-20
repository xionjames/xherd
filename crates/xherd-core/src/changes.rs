//! "Your changes": the files of a worktree the user can commit from xherd
//! (issue #296).

use crate::domain::{Commit, CommitStatus, Task, TaskStatus};

/// The entries of `git status` that are the user's to commit (R1): all but
/// the files of a proposal not yet committed (proposed or approved), the root
/// `AGENTS.md` and `CLAUDE.md`, and nested repositories (listed with a trailing
/// `/`), and the files of a task that is not `todo` which no commit row (but a
/// dropped one) holds: the agent is still writing them, or finished them and
/// has not proposed the commit yet. `path` reads an entry's path; the order is
/// kept.
pub fn your_changes<T>(
    entries: Vec<T>,
    path: impl Fn(&T) -> &str,
    commits: &[Commit],
    tasks: &[Task],
) -> Vec<T> {
    let open: Vec<&str> = commits
        .iter()
        .filter(|c| matches!(c.status, CommitStatus::Proposed | CommitStatus::Approved))
        .flat_map(|c| &c.files)
        .map(|f| f.trim_start_matches("./"))
        .collect();
    let held: Vec<&str> = commits
        .iter()
        .filter(|c| c.status != CommitStatus::Dropped)
        .flat_map(|c| &c.files)
        .map(|f| f.trim_start_matches("./"))
        .collect();
    let agent: Vec<&str> = tasks
        .iter()
        .filter(|t| t.status != TaskStatus::Todo)
        .flat_map(|t| &t.files)
        .map(|f| f.trim_start_matches("./"))
        .filter(|f| !held.contains(f))
        .collect();
    entries
        .into_iter()
        .filter(|e| {
            let p = path(e);
            !p.ends_with('/')
                && !matches!(p, "AGENTS.md" | "CLAUDE.md")
                && !open.contains(&p)
                && !agent.contains(&p)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(status: CommitStatus, file: &str) -> Commit {
        Commit {
            id: "C01".into(),
            subject: "s".into(),
            message: None,
            files: vec![file.into()],
            status,
            tasks: vec![],
            sha: None,
            needs_human: None,
            pushed: None,
        }
    }

    #[test]
    fn keeps_what_no_proposal_or_memory_file_claims() {
        let commits = [
            commit(CommitStatus::Proposed, "./src/proposed.rs"),
            commit(CommitStatus::Approved, "src/approved.rs"),
            commit(CommitStatus::Done, "src/done.rs"),
            commit(CommitStatus::Dropped, "src/dropped.rs"),
        ];
        let entries = vec![
            "AGENTS.md",
            "CLAUDE.md",
            "docs/AGENTS.md",
            "nested/",
            "src/approved.rs",
            "src/done.rs",
            "src/dropped.rs",
            "src/proposed.rs",
        ];
        assert_eq!(
            your_changes(entries, |e| e, &commits, &[]),
            ["docs/AGENTS.md", "src/done.rs", "src/dropped.rs"]
        );
    }

    #[test]
    fn your_changes_leave_out_unfinished_task_files() {
        let task = |status, file: &str| Task {
            id: "T01".into(),
            title: "t".into(),
            status,
            depends: vec![],
            files: vec![file.into()],
            evidence: None,
            verify: None,
            blocked_reason: None,
            source: Default::default(),
        };
        let tasks = [
            task(TaskStatus::Doing, "./a.rs"),
            task(TaskStatus::Done, "b.rs"),
            task(TaskStatus::Done, "c.rs"),
            task(TaskStatus::Todo, "d.rs"),
            task(TaskStatus::Blocked, "e.rs"),
        ];
        let commits = [
            commit(CommitStatus::Done, "c.rs"),
            commit(CommitStatus::Dropped, "e.rs"),
        ];
        let entries = vec!["a.rs", "b.rs", "c.rs", "d.rs", "e.rs", "f.rs"];
        assert_eq!(
            your_changes(entries, |e| e, &commits, &tasks),
            ["c.rs", "d.rs", "f.rs"]
        );
    }
}
