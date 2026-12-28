//! Repo profiles (spec §16.1, R-135): per-repository settings, matched by the
//! repository's remote URL first, then by path. Pure: matching and
//! validation; storage is in `xherd-store`, use in the daemon.
//!
//! Every field but the name and the matches is optional; an unset field falls
//! back to the global setting (`config.json`).

use serde::{Deserialize, Serialize};

use crate::action::ActionDef;
use crate::autonomy::Autonomy;

/// Most actions a profile holds (R18).
pub const MAX_ACTIONS: usize = 20;
pub const MAX_NAME: usize = 60;
pub const MAX_MATCHES: usize = 20;
pub const MAX_INSTRUCTIONS: usize = 4000;
pub const MAX_TEST_COMMAND: usize = 500;
pub const MAX_COPY: usize = 50;
pub const MAX_SETUP: usize = 10;
pub const MAX_SETUP_COMMAND: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Profile {
    /// Assigned on creation; ignored on import.
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// Where it applies: remote URL patterns (`github.com/acme/*`, any scheme
    /// or `git@` form, `*` matches anything) or absolute path prefixes
    /// (`/work/acme`, `~/acme`).
    #[serde(default, rename = "match")]
    pub matches: Vec<String>,
    /// Branch new agents start from, when the request names none (R-135).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    /// Kept for flows that need them; nothing reads them yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staging_branch: Option<String>,
    /// The dropped hotfix flow's base: still read so profiles saved or
    /// exported before keep loading, never written. Remove in a later release.
    #[serde(default, rename = "hotfixBase", skip_serializing)]
    pub dropped_hotfix_base: Option<String>,
    /// Default autonomy of new agents (R-109).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autonomy: Option<Autonomy>,
    /// Tool-permission mode of new agents (R-002a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<crate::permission::PermissionMode>,
    /// Runtime plugin of new agents (`opencode`, `codex`…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    /// Runtime plugin → model of new agents (issue #112); replaces the
    /// global `runtimeModels` entry of that runtime.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub models: std::collections::BTreeMap<String, String>,
    /// Runtime plugin → driver of new agents; replaces the global
    /// `defaultDrivers` entry of that runtime.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub drivers: std::collections::BTreeMap<String, crate::job::Driver>,
    /// Provider connection of new agents that name none; replaces the global
    /// `defaultProvider`. A default, not a ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Replace the global `sensitivePaths` (an empty list switches it off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensitive_paths: Option<Vec<String>>,
    /// Replace the global `maxDiffLines`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_diff_lines: Option<usize>,
    /// Replace the global `jobTokenBudget` (0 = off).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "agentTokenBudget"
    )]
    pub job_token_budget: Option<u64>,
    /// One shell command run in the worktree at each commit proposal; a
    /// failure holds the commit for a human (R-115).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_command: Option<String>,
    /// Same, run before the test command (a linter or formatter check).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lint_command: Option<String>,
    /// Added to the agent's `instructions.md` (spec §16.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Actions copied into new jobs, each approved by the user when saved
    /// (R18, R19).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionDef>,
    /// Exact `mcp__<server>__<tool>` names every job of this repository may
    /// use without asking, added to its agent's (issue #292, R1, R2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_tools: Vec<String>,
    /// Untracked files and folders copied from the source checkout into new
    /// worktrees, relative to the repository root (issue #340, R1, R2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copy: Vec<String>,
    /// Shell commands run in order in a new worktree, before the agent starts
    /// (issue #340, R1, R6). Only ever written by the user.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup: Vec<String>,
    /// Shell commands run in order in a worktree before it is removed
    /// (issue #362, R1). Only ever written by the user.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub teardown: Vec<String>,
}

/// A remote URL as `host/owner/repo`: no scheme, user, `.git` or trailing
/// slash, lower case (hosts do not care, and GitHub paths do not either).
pub fn normalize_url(url: &str) -> String {
    let u = url.trim();
    let u = u.split_once("://").map_or(u, |(_, rest)| rest);
    // `git@host:owner/repo` and `ssh://git@host/owner/repo`
    let u = u.rsplit_once('@').map_or(u, |(_, rest)| rest);
    let u = u.replacen(':', "/", 1);
    let u = u.trim_end_matches('/');
    u.strip_suffix(".git").unwrap_or(u).to_lowercase()
}

fn is_path_pattern(p: &str) -> bool {
    p.starts_with('/') || p.starts_with('~')
}

/// `*` matches any run of characters, `/` included; everything else literally.
fn wildcard(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let [first, rest @ ..] = parts.as_slice() else {
        return false;
    };
    let Some(mut at) = text.strip_prefix(first).map(|t| text.len() - t.len()) else {
        return false;
    };
    let Some((last, middle)) = rest.split_last() else {
        return text == *first;
    };
    for m in middle {
        match text[at..].find(m) {
            Some(i) => at += i + m.len(),
            None => return false,
        }
    }
    text.len() >= at + last.len() && text[at..].ends_with(last)
}

impl Profile {
    /// The most specific match of `remote` (a URL), the length of the
    /// pattern, or `None`.
    fn url_score(&self, remote: &str) -> Option<usize> {
        let remote = normalize_url(remote);
        self.matches
            .iter()
            .filter(|m| !is_path_pattern(m))
            .map(|m| normalize_url(m))
            .filter(|m| wildcard(m, &remote))
            .map(|m| m.len())
            .max()
    }

    /// Same for a local path: a prefix at a folder boundary (`home` replaces a
    /// leading `~`).
    fn path_score(&self, path: &str, home: Option<&str>) -> Option<usize> {
        let path = path.trim_end_matches('/');
        self.matches
            .iter()
            .filter(|m| is_path_pattern(m))
            .filter_map(|m| match (m.strip_prefix('~'), home) {
                (Some(rest), Some(h)) => Some(format!("{}{rest}", h.trim_end_matches('/'))),
                (Some(_), None) => None,
                (None, _) => Some(m.clone()),
            })
            .map(|m| m.trim_end_matches('/').to_string())
            .filter(|m| path == m || path.starts_with(&format!("{m}/")))
            .map(|m| m.len())
            .max()
    }
}

/// The profile for a repository (R-002): by remote URL first, the longest
/// pattern winning, then by path; a tie goes to the earlier profile. `None`
/// when nothing matches.
pub fn resolve<'a>(
    profiles: &'a [Profile],
    remote: Option<&str>,
    path: &str,
    home: Option<&str>,
) -> Option<&'a Profile> {
    let best = |score: &dyn Fn(&Profile) -> Option<usize>| {
        profiles
            .iter()
            .filter_map(|p| score(p).map(|s| (s, p)))
            .fold(None::<(usize, &Profile)>, |acc, (s, p)| match acc {
                Some((bs, _)) if bs >= s => acc,
                _ => Some((s, p)),
            })
            .map(|(_, p)| p)
    };
    remote
        .and_then(|r| best(&|p| p.url_score(r)))
        .or_else(|| best(&|p| p.path_score(path, home)))
}

fn plain(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(char::is_control)
}

fn check_branch(label: &str, b: &Option<String>) -> Result<(), String> {
    match b {
        Some(b)
            if b.is_empty()
                || b.len() > 100
                || b.starts_with('-')
                || b.contains("..")
                || !b
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c)) =>
        {
            Err(format!("{label}: a plain branch name"))
        }
        _ => Ok(()),
    }
}

/// Trim a command; empty means unset; one line, bounded.
fn clean_command(field: &str, c: &mut Option<String>) -> Result<(), String> {
    *c = c
        .take()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty());
    if let Some(c) = c
        && (c.len() > MAX_TEST_COMMAND || c.contains('\n') || c.contains('\0'))
    {
        return Err(format!(
            "{field}: one line, up to {MAX_TEST_COMMAND} characters"
        ));
    }
    Ok(())
}

/// The `copy` entries without `./`, repeated or trailing `/` and repeats; one
/// that could leave the repository or reach git's or xherd's files is refused
/// (issue #340, R3).
fn clean_copy(entries: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for entry in entries {
        let e = entry.trim();
        if e.is_empty() {
            continue;
        }
        let parts: Vec<&str> = e.split('/').filter(|c| !matches!(*c, "" | ".")).collect();
        if parts.is_empty()
            || e.starts_with(['/', '~'])
            || e.chars().any(char::is_control)
            || parts.iter().any(|c| {
                *c == ".." || c.eq_ignore_ascii_case(".git") || c.eq_ignore_ascii_case(".xherd")
            })
        {
            return Err(format!(
                "copy {e:?}: a path inside the repository, not into .git or .xherd"
            ));
        }
        let clean = parts.join("/");
        if !out.contains(&clean) {
            out.push(clean);
        }
    }
    if out.len() > MAX_COPY {
        return Err(format!("copy: up to {MAX_COPY} entries"));
    }
    Ok(out)
}

/// The `setup` or `teardown` commands trimmed, empty ones dropped; each one
/// line. `field` names the list in the refusal.
fn clean_setup(field: &str, commands: &[String]) -> Result<Vec<String>, String> {
    let out: Vec<String> = commands
        .iter()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .collect();
    if out.len() > MAX_SETUP {
        return Err(format!("{field}: up to {MAX_SETUP} commands"));
    }
    if out
        .iter()
        .any(|c| c.chars().count() > MAX_SETUP_COMMAND || c.contains(['\n', '\r', '\0']))
    {
        return Err(format!(
            "{field}: one line each, up to {MAX_SETUP_COMMAND} characters"
        ));
    }
    Ok(out)
}

/// Clean up and validate a profile the user sent (trims, drops empty and
/// repeated entries). `others` are the names of the other profiles.
pub fn check(p: &mut Profile, others: &[&str]) -> Result<(), String> {
    p.name = p.name.trim().to_string();
    p.runtime = p
        .runtime
        .take()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty());
    p.models = crate::model::clean_map(std::mem::take(&mut p.models))
        .map_err(|e| format!("models: {e}"))?;
    if !plain(&p.name) || p.name.chars().count() > MAX_NAME {
        return Err(format!("name: 1 to {MAX_NAME} characters"));
    }
    if others.iter().any(|o| o.eq_ignore_ascii_case(&p.name)) {
        return Err(format!("a profile named {:?} exists", p.name));
    }
    let mut ms: Vec<String> = Vec::new();
    for m in &p.matches {
        let m = m.trim();
        if m.is_empty() {
            continue;
        }
        if !plain(m) || m.len() > 200 || m.contains(char::is_whitespace) {
            return Err("match: short URL patterns or absolute paths, no spaces".into());
        }
        if !is_path_pattern(m) && !m.contains('/') && !m.contains(':') {
            return Err(format!(
                "match {m:?}: use host/owner/repo or an absolute path"
            ));
        }
        if !ms.iter().any(|x| x == m) {
            ms.push(m.to_string());
        }
    }
    if ms.is_empty() || ms.len() > MAX_MATCHES {
        return Err(format!("match: 1 to {MAX_MATCHES} entries"));
    }
    p.matches = ms;
    check_branch("baseBranch", &p.base_branch)?;
    check_branch("stagingBranch", &p.staging_branch)?;
    p.dropped_hotfix_base = None;
    if let Some(a) = p.autonomy
        && !a.selectable()
    {
        return Err("autonomy never is not available yet (v1.x, R-1209)".into());
    }
    if let Some(globs) = &p.sensitive_paths {
        let mut out: Vec<String> = Vec::new();
        for g in globs {
            let g = g.trim();
            if g.is_empty() || g.len() > 200 || !plain(g) || g.starts_with('/') {
                return Err("sensitivePaths: short relative globs, one per entry".into());
            }
            if !out.iter().any(|o| o == g) {
                out.push(g.to_string());
            }
        }
        p.sensitive_paths = Some(out);
    }
    if let Some(n) = p.max_diff_lines
        && !(1..=1_000_000).contains(&n)
    {
        return Err("maxDiffLines must be 1 to 1000000".into());
    }
    clean_command("testCommand", &mut p.test_command)?;
    clean_command("lintCommand", &mut p.lint_command)?;
    p.instructions = p
        .instructions
        .take()
        .map(|i| i.trim().to_string())
        .filter(|i| !i.is_empty());
    if let Some(i) = &p.instructions
        && (i.chars().count() > MAX_INSTRUCTIONS || i.contains('\0'))
    {
        return Err(format!("instructions: up to {MAX_INSTRUCTIONS} characters"));
    }
    if p.actions.len() > MAX_ACTIONS {
        return Err(format!("actions: up to {MAX_ACTIONS} entries"));
    }
    for i in 0..p.actions.len() {
        crate::action::check_def(&mut p.actions[i])
            .map_err(|e| format!("actions: {}", e.message))?;
        if p.actions[..i].iter().any(|a| a.id == p.actions[i].id) {
            return Err(format!("actions: id {:?} is used twice", p.actions[i].id));
        }
    }
    crate::mcp::check_tools(&p.mcp_tools)?;
    p.copy = clean_copy(&p.copy)?;
    p.setup = clean_setup("setup", &p.setup)?;
    p.teardown = clean_setup("teardown", &p.teardown)?;
    Ok(())
}

/// A new profile drafted from what a job learned, for the user to read and
/// save (nothing is saved here): it matches `pattern` (the repository's
/// remote, else its folder), starts from the job's base branch, and keeps
/// the job's actions the user allowed. The test and lint commands are the
/// `test` and `lint` actions that ran well.
pub fn draft(job: &crate::Job, pattern: &str) -> Profile {
    let name = pattern
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(pattern)
        .to_string();
    let ok = |id: &str| {
        job.actions
            .iter()
            .find(|a| a.def.id == id && a.succeeded)
            .map(|a| a.def.run.clone())
    };
    Profile {
        name,
        matches: vec![pattern.to_string()],
        base_branch: job.base.clone(),
        test_command: ok("test"),
        lint_command: ok("lint"),
        actions: job
            .actions
            .iter()
            .filter(|a| a.approved.is_some() || a.succeeded)
            .map(|a| a.def.clone())
            .collect(),
        ..Profile::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_provider_round_trips_and_is_skipped_when_none() {
        let mut p = Profile::default();
        assert!(serde_json::to_value(&p).unwrap().get("provider").is_none());
        p.provider = Some("work".into());
        let back: Profile = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(back.provider.as_deref(), Some("work"));
    }

    fn prof(name: &str, matches: &[&str]) -> Profile {
        Profile {
            id: name.into(),
            name: name.into(),
            matches: matches.iter().map(|s| s.to_string()).collect(),
            ..Profile::default()
        }
    }

    #[test]
    fn mcp_tools_are_checked_and_optional_on_the_wire() {
        let mut p = prof("acme", &["github.com/acme/*"]);
        p.mcp_tools = vec!["mcp__jira__get_issue".into()];
        check(&mut p, &[]).unwrap();
        p.mcp_tools = vec!["Bash(ls)".into()];
        assert!(check(&mut p, &[]).unwrap_err().contains("Bash(ls)"));
        let none: Profile = serde_json::from_str(r#"{"name":"a","match":["x/y"]}"#).unwrap();
        assert!(none.mcp_tools.is_empty());
        assert!(
            serde_json::to_value(&none)
                .unwrap()
                .get("mcpTools")
                .is_none()
        );
    }

    #[test]
    fn a_profile_with_the_dropped_hotfix_base_still_loads_and_loses_it() {
        let p: Profile = serde_json::from_str(
            r#"{"id":"a","name":"a","match":["/w"],"hotfixBase":"release","stagingBranch":"staging"}"#,
        )
        .unwrap();
        assert_eq!(p.staging_branch.as_deref(), Some("staging"));
        let json = serde_json::to_string(&p).unwrap();
        assert!(!json.contains("hotfixBase"), "{json}");
    }

    #[test]
    fn urls_normalise() {
        for u in [
            "https://github.com/Acme/App.git",
            "git@github.com:acme/app.git",
            "ssh://git@github.com/acme/app",
            "https://user:tok@github.com/acme/app/",
        ] {
            assert_eq!(normalize_url(u), "github.com/acme/app", "{u}");
        }
    }

    #[test]
    fn wildcards() {
        assert!(wildcard("github.com/acme/*", "github.com/acme/app"));
        assert!(wildcard("github.com/*/app", "github.com/acme/app"));
        assert!(wildcard("*", "anything"));
        assert!(wildcard("a*b*c", "aXXbYYc"));
        assert!(!wildcard("github.com/acme/*", "github.com/other/app"));
        assert!(!wildcard("github.com/acme/app", "github.com/acme/app2"));
        assert!(!wildcard("a*b", "a"));
    }

    #[test]
    fn url_beats_path_and_longest_wins() {
        let ps = [
            prof("work", &["github.com/acme/*"]),
            prof("app", &["git@github.com:acme/app.git"]),
            prof("dir", &["/work/acme"]),
        ];
        let name = |r, p| resolve(&ps, r, p, None).map(|p| p.name.as_str());
        assert_eq!(name(Some("https://github.com/acme/app"), "/x"), Some("app"));
        assert_eq!(
            name(Some("https://github.com/acme/other"), "/x"),
            Some("work")
        );
        // no remote match: the path decides
        assert_eq!(
            name(Some("https://gitlab.com/a/b"), "/work/acme/app"),
            Some("dir")
        );
        assert_eq!(name(None, "/work/acme"), Some("dir"));
        assert_eq!(name(None, "/work/acme2"), None);
    }

    #[test]
    fn tilde_needs_a_home() {
        let ps = [prof("h", &["~/acme"])];
        assert!(resolve(&ps, None, "/home/me/acme/x", Some("/home/me")).is_some());
        assert!(resolve(&ps, None, "/home/me/acme/x", None).is_none());
    }

    #[test]
    fn check_cleans_and_refuses() {
        let mut p = prof("A", &[" github.com/acme/* ", "", "github.com/acme/*"]);
        p.test_command = Some("  cargo test ".into());
        p.lint_command = Some("  ".into());
        p.sensitive_paths = Some(vec![" infra/** ".into()]);
        assert_eq!(check(&mut p, &[]), Ok(()));
        assert_eq!(p.matches, ["github.com/acme/*"]);
        assert_eq!(p.test_command.as_deref(), Some("cargo test"));
        assert_eq!(p.lint_command, None);
        assert_eq!(p.sensitive_paths, Some(vec!["infra/**".to_string()]));

        let bad = |f: fn(&mut Profile)| {
            let mut p = prof("A", &["github.com/acme/*"]);
            f(&mut p);
            check(&mut p, &["b"]).is_err()
        };
        assert!(bad(|p| p.name = " ".into()));
        assert!(bad(|p| p.name = "B".into())); // taken, case-insensitive
        assert!(bad(|p| p.matches = vec![]));
        assert!(bad(|p| p.matches = vec!["acme".into()]));
        assert!(bad(|p| p.base_branch = Some("-x".into())));
        assert!(bad(|p| p.base_branch = Some("a b".into())));
        assert!(bad(|p| p.max_diff_lines = Some(0)));
        assert!(bad(|p| p.autonomy = Some(Autonomy::Never)));
        assert!(bad(|p| p.sensitive_paths = Some(vec!["/etc".into()])));
        assert!(bad(|p| p.test_command = Some("a\nb".into())));
        assert!(bad(|p| p.lint_command = Some("a\nb".into())));
    }

    #[test]
    fn actions_are_checked_cleaned_and_round_trip() {
        let def = |id: &str, cwd: &str| ActionDef {
            id: id.into(),
            label: " Dev server ".into(),
            run: " npm run dev ".into(),
            cwd: cwd.into(),
            ..ActionDef::default()
        };
        let mut p = prof("A", &["github.com/acme/*"]);
        p.actions = vec![def("dev", "./web//app/")];
        assert_eq!(check(&mut p, &[]), Ok(()));
        assert_eq!(p.actions[0].label, "Dev server");
        assert_eq!(p.actions[0].run, "npm run dev");
        assert_eq!(p.actions[0].cwd, "web/app");
        let back: Profile = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back.actions, p.actions);
        // none: the key is not written, and old profiles load
        let none = serde_json::to_string(&prof("B", &["/w"])).unwrap();
        assert!(!none.contains("actions"), "{none}");

        let bad = |actions: Vec<ActionDef>| {
            let mut p = prof("A", &["github.com/acme/*"]);
            p.actions = actions;
            check(&mut p, &[]).is_err()
        };
        assert!(bad(vec![def("Bad Id", "")]));
        assert!(bad(vec![def("dev", "../x")]));
        assert!(bad(vec![def("dev", "/abs")]));
        assert!(bad(vec![def("dev", ""), def("dev", "web")]));
        assert!(bad(vec![ActionDef {
            run: "a\nb".into(),
            ..def("dev", "")
        }]));
        assert!(bad((0..=MAX_ACTIONS)
            .map(|i| def(&format!("a{i}"), ""))
            .collect()));
    }

    #[test]
    fn copy_and_setup_are_cleaned_bounded_and_round_trip() {
        let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut p = prof("A", &["github.com/acme/*"]);
        p.copy = strings(&[" ./.env ", "", "web//certs/", ".env", "a/./b", ".gitignore"]);
        p.setup = strings(&[" pnpm install ", "", "make db", "make db"]);
        assert_eq!(check(&mut p, &[]), Ok(()));
        assert_eq!(p.copy, [".env", "web/certs", "a/b", ".gitignore"]);
        assert_eq!(p.setup, ["pnpm install", "make db", "make db"]);
        let back: Profile = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        // none: the keys are not written, and old profiles load
        let none = serde_json::to_value(prof("B", &["/w"])).unwrap();
        assert!(none.get("copy").is_none() && none.get("setup").is_none());

        let bad = |copy: &[&str], setup: &[&str]| {
            let mut p = prof("A", &["github.com/acme/*"]);
            p.copy = strings(copy);
            p.setup = strings(setup);
            check(&mut p, &[]).is_err()
        };
        for entry in [
            "/etc/passwd",
            "~/.ssh",
            ".",
            "./",
            "..",
            "a/../../b",
            ".git",
            "a/.GIT/config",
            ".xherd/job.json",
            "a\nb",
        ] {
            assert!(bad(&[entry], &[]), "{entry:?}");
        }
        let many: Vec<String> = (0..=MAX_COPY).map(|i| format!("f{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(bad(&many, &[]));
        assert!(!bad(&many[..MAX_COPY], &[]));
        assert!(bad(&[], &["true"; MAX_SETUP + 1]));
        assert!(!bad(&[], &["true"; MAX_SETUP]));
        assert!(bad(&[], &["a\nb"]));
        assert!(bad(&[], &["a\rb"]));
        assert!(bad(&[], &[&"é".repeat(MAX_SETUP_COMMAND + 1)]));
        assert!(!bad(&[], &[&"é".repeat(MAX_SETUP_COMMAND)]));
    }

    #[test]
    fn teardown_is_cleaned_bounded_and_round_trips() {
        let mut p = prof("A", &["github.com/acme/*"]);
        p.teardown = vec![" dropdb app ".into(), "".into()];
        assert_eq!(check(&mut p, &[]), Ok(()));
        assert_eq!(p.teardown, ["dropdb app"]);
        let back: Profile = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        // none: the key is not written, and old profiles load
        let none = serde_json::to_value(prof("B", &["/w"])).unwrap();
        assert!(none.get("teardown").is_none());
        let old: Profile = serde_json::from_str(r#"{"name":"a","match":["x/y"]}"#).unwrap();
        assert!(old.teardown.is_empty());

        let refusal = |commands: Vec<String>| {
            let mut p = prof("A", &["github.com/acme/*"]);
            p.teardown = commands;
            check(&mut p, &[]).err()
        };
        assert_eq!(refusal(vec!["true".into(); MAX_SETUP]), None);
        assert_eq!(refusal(vec!["é".repeat(MAX_SETUP_COMMAND)]), None);
        for bad in [
            vec!["true".into(); MAX_SETUP + 1],
            vec!["é".repeat(MAX_SETUP_COMMAND + 1)],
            vec!["a\nb".into()],
        ] {
            assert!(refusal(bad).unwrap().starts_with("teardown: "));
        }
    }

    #[test]
    fn json_is_camel_case_with_match() {
        let p: Profile = serde_json::from_str(
            r#"{"name":"A","match":["github.com/a/b"],"baseBranch":"develop","maxDiffLines":5}"#,
        )
        .unwrap();
        assert_eq!(p.base_branch.as_deref(), Some("develop"));
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["match"][0], "github.com/a/b");
        assert!(serde_json::from_str::<Profile>(r#"{"name":"A","bogus":1}"#).is_err());
    }

    #[test]
    fn a_draft_keeps_the_jobs_allowed_actions_and_what_ran_well() {
        use crate::action::{ActionDef, JobAction, detected};
        let mut j = crate::Job::new("a", 0);
        j.base = Some("main".into());
        let def = |id: &str, run: &str| ActionDef {
            id: id.into(),
            label: id.into(),
            run: run.into(),
            ..ActionDef::default()
        };
        let mut test = detected(def("test", "cargo test"));
        test.approved = Some("h".into());
        test.succeeded = true;
        let mut lint = detected(def("lint", "cargo clippy"));
        lint.approved = Some("h".into());
        let never = detected(def("dev", "pnpm dev"));
        j.actions = vec![test, lint, never as JobAction];
        let p = draft(&j, "github.com/acme/app");
        assert_eq!(p.name, "app");
        assert_eq!(p.matches, ["github.com/acme/app"]);
        assert_eq!(p.base_branch.as_deref(), Some("main"));
        assert_eq!(p.test_command.as_deref(), Some("cargo test"));
        assert_eq!(p.lint_command, None);
        assert!(p.copy.is_empty() && p.setup.is_empty() && p.teardown.is_empty());
        let ids: Vec<_> = p.actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["test", "lint"]);
        assert_eq!(draft(&j, "/work/app/").name, "app");
    }
}
