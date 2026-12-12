//! "Your changes": the files of a worktree the user can commit from xherd
//! (issue #296).

use crate::domain::{Commit, CommitStatus};

/// The entries of `git status` that are the user's to commit (R1): all but
/// the files of a proposal not yet committed (proposed or approved), the root
/// `AGENTS.md` and `CLAUDE.md`, and nested repositories (listed with a trailing
/// `/`). `path` reads an entry's path; the order is kept.
pub fn your_changes<T>(entries: Vec<T>, path: impl Fn(&T) -> &str, commits: &[Commit]) -> Vec<T> {
    let open: Vec<&str> = commits
        .iter()
        .filter(|c| matches!(c.status, CommitStatus::Proposed | CommitStatus::Approved))
        .flat_map(|c| &c.files)
        .map(|f| f.trim_start_matches("./"))
        .collect();
    entries
        .into_iter()
        .filter(|e| {
            let p = path(e);
            !p.ends_with('/') && !matches!(p, "AGENTS.md" | "CLAUDE.md") && !open.contains(&p)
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
            your_changes(entries, |e| e, &commits),
            ["docs/AGENTS.md", "src/done.rs", "src/dropped.rs"]
        );
    }
}
