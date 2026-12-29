//! xherd `tasks.md` (spec §7.3). Each task is a heading with a stable id and
//! a bullet list of fields:
//!
//! ```markdown
//! ## T01: Add the store
//! - status: todo
//! - files: `src/store.rs`, `src/lib.rs`
//! - depends: none
//! - verify: cargo test -p store
//! ```
//!
//! Unknown fields (refs, contract, tier…) are ignored here.

use xherd_core::domain::{Task, TaskSource, TaskStatus};

fn heading(line: &str) -> Option<(String, String)> {
    let rest = line.trim_start_matches('#');
    let level = line.len() - rest.len();
    if !(2..=4).contains(&level) || !rest.starts_with(' ') {
        return None;
    }
    let rest = rest.trim_start();
    let digits = rest.strip_prefix('T')?;
    let n = digits.chars().take_while(char::is_ascii_digit).count();
    if n == 0 {
        return None;
    }
    let id = format!("T{}", &digits[..n]);
    let title = digits[n..]
        .trim_start_matches([':', '.', ' ', '-', '—'])
        .trim()
        .to_string();
    Some((id, title))
}

/// The `T01` of a task heading.
pub(crate) fn heading_id(line: &str) -> Option<String> {
    heading(line).map(|(id, _)| id)
}

/// `cargo test` flags that take the next word as their value.
const CARGO_VALUE_FLAGS: &[&str] = &[
    "-p",
    "--package",
    "--manifest-path",
    "--features",
    "-F",
    "--target",
    "--test",
    "--bin",
    "--example",
    "--bench",
    "-j",
    "--jobs",
    "--profile",
    "--exclude",
    "--target-dir",
    "--color",
    "--message-format",
    "--config",
    "-Z",
];

/// `cargo test` takes one test-name filter before `--`; a second one is a
/// usage error. Returns the command with `--` put before the first filter
/// (`cargo test -p x a b` becomes `cargo test -p x -- a b`), or `None` when
/// nothing needs fixing or the command is not plain enough to be sure (quotes,
/// variables, redirects): never change a command on doubt.
pub fn fix_cargo_filters(command: &str) -> Option<String> {
    if command.contains(['\'', '"', '`', '$', '(', ')', '<', '>', '\\', '\n']) {
        return None;
    }
    let mut words: Vec<String> = command.split_whitespace().map(str::to_string).collect();
    let is_op = |w: &str| matches!(w, "&&" | "||" | ";" | "|");
    if words
        .iter()
        .any(|w| !is_op(w) && w.contains([';', '|', '&']))
    {
        return None;
    }
    let mut insert = Vec::new();
    let mut i = 0;
    while i < words.len() {
        // One segment: words up to the next operator.
        let end = words[i..]
            .iter()
            .position(|w| is_op(w))
            .map_or(words.len(), |p| i + p);
        let seg = &words[i..end];
        if seg.first().map(String::as_str) == Some("cargo") {
            let mut k = 1;
            if seg.get(k).is_some_and(|w| w.starts_with('+')) {
                k += 1;
            }
            if seg.get(k).map(String::as_str) == Some("test") {
                let mut positional = Vec::new();
                k += 1;
                while k < seg.len() && seg[k] != "--" {
                    if CARGO_VALUE_FLAGS.contains(&seg[k].as_str()) {
                        k += 1;
                    } else if !seg[k].starts_with('-') {
                        positional.push(i + k);
                    }
                    k += 1;
                }
                if positional.len() > 1 {
                    insert.push(positional[0]);
                }
            }
        }
        i = end + 1;
    }
    if insert.is_empty() {
        return None;
    }
    for at in insert.into_iter().rev() {
        words.insert(at, "--".to_string());
    }
    Some(words.join(" "))
}

fn list(v: &str) -> Vec<String> {
    let v = v.trim();
    if matches!(v.to_ascii_lowercase().as_str(), "" | "none" | "-" | "—") {
        return Vec::new();
    }
    v.split(',')
        .map(|s| s.trim().trim_matches('`').trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn status(v: &str) -> Option<TaskStatus> {
    match v.trim().trim_matches('`').to_ascii_lowercase().as_str() {
        "todo" => Some(TaskStatus::Todo),
        "doing" => Some(TaskStatus::Doing),
        "done" => Some(TaskStatus::Done),
        "blocked" => Some(TaskStatus::Blocked),
        _ => None,
    }
}

/// `text` without the progress lines of task sections (`- status:` and
/// `- evidence:` under a task heading) and without the whole sections of
/// tasks with `source: review` or `source: pr`, byte for byte otherwise.
/// Recording progress is not a content change of the tasks document (R-107),
/// and neither are fix tasks added by a review or a PR round: those are
/// approved through their own gates (review, pr-review, commits), so adding
/// them must not re-open the tasks gate.
pub fn without_progress(text: &str) -> String {
    fn field(bare: &str) -> Option<(String, &str)> {
        let item = bare.trim_start();
        let (k, v) = item
            .strip_prefix("- ")
            .or_else(|| item.strip_prefix("* "))?
            .split_once(':')?;
        Some((k.trim().to_ascii_lowercase(), v.trim().trim_matches('`')))
    }
    let mut out = String::with_capacity(text.len());
    // The task section being read, kept until its end shows whether it is a
    // fix task (dropped) or not (written out).
    let mut section: Option<(String, bool)> = None;
    let flush = |out: &mut String, s: Option<(String, bool)>| {
        if let Some((body, false)) = s {
            out.push_str(&body);
        }
    };
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        if bare.starts_with('#') {
            flush(&mut out, section.take());
            if heading(bare).is_some() {
                section = Some((line.to_string(), false));
                continue;
            }
        } else if let Some((body, fix)) = &mut section {
            match field(bare) {
                Some((k, _)) if k == "status" || k == "evidence" => {}
                Some((k, v)) if k == "source" => {
                    *fix |= matches!(v.to_ascii_lowercase().as_str(), "review" | "pr");
                    body.push_str(line);
                }
                _ => body.push_str(line),
            }
            continue;
        }
        out.push_str(line);
    }
    flush(&mut out, section);
    out
}

pub fn parse(text: &str) -> Result<Vec<Task>, String> {
    let mut tasks: Vec<Task> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let at = i + 1;
        if let Some((id, title)) = heading(line) {
            if tasks.iter().any(|t| t.id == id) {
                return Err(format!("tasks.md:{at}: duplicate task {id}"));
            }
            tasks.push(Task {
                id,
                title,
                status: TaskStatus::Todo,
                depends: Vec::new(),
                files: Vec::new(),
                evidence: None,
                verify: None,
                blocked_reason: None,
                source: TaskSource::Spec,
            });
            continue;
        }
        if line.starts_with('#') {
            // Any other heading ends the current task's field list.
            continue;
        }
        let (Some(t), Some(item)) = (
            tasks.last_mut(),
            line.trim_start()
                .strip_prefix("- ")
                .or_else(|| line.trim_start().strip_prefix("* ")),
        ) else {
            continue;
        };
        let Some((key, value)) = item.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "status" => {
                t.status = status(value).ok_or_else(|| {
                    format!("tasks.md:{at}: status {value:?} is not todo, doing, done or blocked")
                })?;
            }
            "files" => t.files = list(value),
            "depends" => t.depends = list(value),
            "source" => {
                t.source = match value.trim_matches('`').to_ascii_lowercase().as_str() {
                    "review" => TaskSource::Review,
                    "pr" => TaskSource::Pr,
                    _ => TaskSource::Spec,
                }
            }
            "evidence" if !value.is_empty() => t.evidence = Some(value.to_string()),
            "verify" if !value.is_empty() => t.verify = Some(value.trim_matches('`').to_string()),
            _ => {}
        }
    }
    if tasks.is_empty() {
        return Err("tasks.md: no tasks found (headings like `## T01: title`)".into());
    }
    for t in &tasks {
        if let Some(d) = t
            .depends
            .iter()
            .find(|d| !tasks.iter().any(|o| &o.id == *d))
        {
            return Err(format!("tasks.md: {} depends on unknown task {d}", t.id));
        }
    }
    Ok(tasks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_of_a_task() {
        let t = parse(
            "## T01: a\n- files: x\n\n## T02: b\n- source: `review`\n\n## T03: c\n- source: spec\n",
        )
        .unwrap();
        let s: Vec<_> = t.iter().map(|t| t.source).collect();
        assert_eq!(s, [TaskSource::Spec, TaskSource::Review, TaskSource::Spec]);
    }

    const SAMPLE: &str = "\
---
ticket: SC-1
---
# Tasks

## T01: Add the store
- status: done
- files: `src/store.rs`, `src/lib.rs`
- depends: none
- evidence: unit tests pass
- refs: R1

## T02 — Wire the API
- status: todo
- files: src/api.rs
- depends: T01
- verify: `cargo test -p api`

## Assumptions
- none
";

    #[test]
    fn cargo_filters_are_fixed_only_when_there_are_two() {
        let fix = fix_cargo_filters;
        assert_eq!(
            fix("cargo test -p xherd-core job agent_def").as_deref(),
            Some("cargo test -p xherd-core -- job agent_def")
        );
        assert_eq!(
            fix("cargo +nightly test a b c").as_deref(),
            Some("cargo +nightly test -- a b c")
        );
        assert_eq!(
            fix("cargo fmt --check && cargo test -p x a b | tail").as_deref(),
            Some("cargo fmt --check && cargo test -p x -- a b | tail")
        );
        assert_eq!(fix("cargo test -p x"), None);
        assert_eq!(fix("cargo test -p x job"), None);
        assert_eq!(fix("cargo test -p x job -- a b"), None);
        assert_eq!(fix("cargo test -- a b"), None);
        assert_eq!(fix("cargo test --features f -p x job"), None);
        assert_eq!(fix("cargo build a b"), None);
        assert_eq!(fix("grep -q a b file"), None);
        assert_eq!(fix("cargo test -p x 'a b' c"), None);
        assert_eq!(fix("cargo test -p x a b; echo $?"), None);
    }

    #[test]
    fn parses_tasks() {
        let t = parse(SAMPLE).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].id, "T01");
        assert_eq!(t[0].title, "Add the store");
        assert_eq!(t[0].status, TaskStatus::Done);
        assert_eq!(t[0].files, ["src/store.rs", "src/lib.rs"]);
        assert!(t[0].depends.is_empty());
        assert_eq!(t[0].evidence.as_deref(), Some("unit tests pass"));
        assert_eq!(t[1].title, "Wire the API");
        assert_eq!(t[1].depends, ["T01"]);
        assert_eq!(t[1].verify.as_deref(), Some("cargo test -p api"));
    }

    #[test]
    fn progress_lines_dropped() {
        let base = without_progress(SAMPLE);
        assert!(!base.contains("status:") && !base.contains("evidence:"));
        assert!(
            base.contains("- files: src/api.rs\n") && base.contains("## Assumptions\n- none\n")
        );
        let progressed = SAMPLE
            .replace(
                "- status: todo",
                "- status: done\n- evidence: api tests pass",
            )
            .replace(
                "- status: done\n- files: `src/store",
                "* Status: `doing`\n- files: `src/store",
            );
        assert_eq!(without_progress(&progressed), base);
        // Outside task sections, and other fields, are content.
        assert_eq!(
            without_progress("# Notes\n- status: x\n"),
            "# Notes\n- status: x\n"
        );
        assert_ne!(
            without_progress(&SAMPLE.replace("src/api.rs", "src/x.rs")),
            base
        );
    }

    #[test]
    fn fix_tasks_are_not_content() {
        let base = without_progress(SAMPLE);
        let review =
            "## T03: Fix the leak\n- status: done\n- source: `review`\n- files: src/api.rs\n\n";
        let pr = "### T04: Rename per comment\n- source: PR\n- files: src/api.rs\n";
        let fixed = SAMPLE.replace("## Assumptions", &format!("{review}## Assumptions")) + pr;
        assert_eq!(without_progress(&fixed), base);
        // A new task from the spec is still a change.
        let added = SAMPLE.replace(
            "## Assumptions",
            "## T03: More\n- source: spec\n- files: a\n\n## Assumptions",
        );
        assert_ne!(without_progress(&added), base);
    }

    /// In `plan.md` the tasks sit between other sections.
    #[test]
    fn progress_and_fix_tasks_in_a_plan_are_not_content() {
        let plan = "## Requirements\n- R1: x\n\n## Tasks\n\n### T01: a\n- status: todo\n- files: a.rs\n\n## Open questions\nNone.\n\n## Assumptions\n- None.\n";
        let progressed = plan.replace("status: todo", "status: done\n- evidence: ok");
        let fixed = progressed.replace(
            "## Open questions",
            "### T02: fix\n- status: todo\n- source: review\n- files: a.rs\n\n## Open questions",
        );
        assert_eq!(without_progress(&fixed), without_progress(plan));
        assert_eq!(parse(&fixed).unwrap().len(), 2);
        assert_ne!(
            without_progress(&plan.replace("R1: x", "R1: y")),
            without_progress(plan)
        );
    }

    #[test]
    fn errors() {
        assert!(parse("# nothing\n").is_err());
        assert!(
            parse("## T01: a\n## T01: b\n")
                .unwrap_err()
                .contains("duplicate")
        );
        assert!(
            parse("## T01: a\n- status: maybe\n")
                .unwrap_err()
                .contains(":2:")
        );
        assert!(
            parse("## T01: a\n- depends: T09\n")
                .unwrap_err()
                .contains("T09")
        );
    }
}
