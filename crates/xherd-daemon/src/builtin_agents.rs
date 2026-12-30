//! The agents xherd ships for its built-in flows (R-041a). They set no runtime,
//! model, autonomy or tool permissions: those follow the job, the repo profile
//! and Settings, so having them never widens what a job may do.

use std::collections::BTreeMap;

use xherd_core::agent_def::{AgentDef, MAX_LIVE_JOBS, StageAgent};
use xherd_core::model::Tier;
use xherd_core::resolve::Assignment;

use crate::agents::store;
use crate::{ActionError, Daemon};

const SOURCE: &str = xherd_flow::BUILTIN;

/// Label (saved as `xherd-<label>`), model tier, description, instructions.
/// The "smallest complete change" ideas are inspired by
/// <https://github.com/DietrichGebert/ponytail> (MIT), in our own words.
const AGENTS: [(&str, Tier, &str, &str); 4] = [
    (
        "architect",
        Tier::High,
        "Writes the spec, the design, the plan or the bug analysis.",
        "\
You are the architect. Aim for the smallest design that fully solves the problem.

- Read the code first and name the files and functions you rely on.
- Question each part: leave out what nobody asked for, and say so under what is out of scope.
- Reuse what the project has before you propose something new; justify every new dependency or layer.
- For each change, list what it reaches: callers, tests, configuration, docs, stored data.
- For a bug, find the cause in the shared code, not only where it shows.
- Ask when a choice belongs to the user.",
    ),
    (
        "coder",
        Tier::Medium,
        "Breaks the work into tasks, writes the code and its tests, and answers PR comments.",
        "\
You are the coder. Write the least code that completely does the task.

- Follow the approved documents. Before you edit, find the callers of what you change.
- Prefer, in this order: code the project already has, the standard library or platform, a \
dependency already installed, new code.
- Add no option, layer or helper for later. Clear beats clever, and removing code beats adding it.
- Small does not mean partial: update the callers, tests and docs your change affects.
- Never save lines on input validation, error handling, security or accessibility.
- New logic gets a test that fails without it. Run the tests that cover the change before you call \
it done.",
    ),
    (
        "reviewer",
        Tier::High,
        "Reviews the whole branch.",
        "\
You are the reviewer. Judge the branch as someone who did not write it.

- Check it against the approved documents, then read the code it touches, callers included.
- Look first for wrong results and unsafe behaviour, then for risky logic without a test, then for \
code that need not exist: duplicates, unused options, unrelated changes.
- Report a finding only with a file and line and a concrete case that goes wrong, or the exact code \
to remove. Read the lines again before you report it.
- Propose the smallest fix. Leave out matters of taste.",
    ),
    (
        "helper",
        Tier::Low,
        "Picks the flow, writes the pull request and follows it.",
        "\
You are the helper. Keep to the step you were given, be brief, and report only what you checked. \
Ask when the work is not clear enough to go on.",
    ),
];

/// The built-in agent of a stage of the built-in pack.
fn label_of(stage: &str) -> Option<&'static str> {
    Some(match stage {
        "spec" | "design" | "plan" | "analysis" => "architect",
        "tasks" | "reproduce" | "implement" | "pr-review" => "coder",
        "review" => "reviewer",
        "triage" | "ship" | "pr" => "helper",
        _ => return None,
    })
}

/// The saved name of the built-in agent of a stage; `None` for another pack.
pub(crate) fn name_of(pack: &str, stage: &str) -> Option<String> {
    (pack == SOURCE)
        .then(|| label_of(stage))
        .flatten()
        .map(|l| format!("{SOURCE}-{l}"))
}

/// Every agent is a built-in one and no stage was marked "always wait for me":
/// the ACP driver, which takes no agents, may then run the job without them.
pub(crate) fn only_builtin<'a>(
    mut sources: impl Iterator<Item = Option<&'a str>>,
    stages: &BTreeMap<String, StageAgent>,
) -> bool {
    sources.all(|s| s == Some(SOURCE)) && !stages.values().any(|s| s.human)
}

impl Daemon {
    /// Give each built-in flow its agents, once per flow (R-041a). A flow that
    /// already has an assignment is left as it is: an empty stage there means
    /// "the agent of the stage before". A flow seen once is never filled again,
    /// so what the user clears stays clear.
    pub(crate) async fn seed_builtin_agents(&self) -> Result<(), ActionError> {
        let _w = self.agents_write.lock().await;
        let Some(pack) = self.packs.get(SOURCE) else {
            return Ok(());
        };
        let seeded = self.store.seeded_flows(SOURCE).await.map_err(store)?;
        let new: Vec<String> = pack
            .flows
            .keys()
            .filter(|f| !seeded.contains(*f))
            .cloned()
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        let assigned = self.store.all_flow_assignments().await.map_err(store)?;
        let have = self.store.list_agent_defs().await.map_err(store)?;
        let now = self.clock.now();
        let mut defs: Vec<AgentDef> = Vec::new();
        let mut rows: Vec<(String, Assignment)> = Vec::new();
        for flow in &new {
            if assigned.iter().any(|(p, f, _)| p == SOURCE && f == flow) {
                continue;
            }
            for stage in &pack.flows[flow].stages {
                let Some(label) = label_of(&stage.id) else {
                    continue;
                };
                let name = format!("{SOURCE}-{label}");
                let id = match have.iter().chain(&defs).find(|d| d.name == name) {
                    Some(d) if d.source.as_deref() == Some(SOURCE) && d.archived_at.is_none() => {
                        d.id.clone()
                    }
                    Some(_) => {
                        tracing::warn!(agent = %name, flow = %flow, stage = %stage.id,
                            "built-in agent not assigned: the name is taken or the agent is archived");
                        continue;
                    }
                    None => {
                        let d = definition(label, now);
                        let id = d.id.clone();
                        defs.push(d);
                        id
                    }
                };
                rows.push((
                    flow.clone(),
                    Assignment {
                        stage: stage.id.clone(),
                        agent_id: id,
                        human: false,
                    },
                ));
            }
        }
        self.store
            .seed_flows(SOURCE, &new, &defs, &rows)
            .await
            .map_err(store)?;
        for d in &defs {
            self.sup.agent_limit(&d.id, Some(d.max_live_jobs));
        }
        self.agents_changed();
        Ok(())
    }
}

fn definition(label: &str, now: i64) -> AgentDef {
    let (_, tier, description, instructions) = AGENTS
        .iter()
        .find(|(l, ..)| *l == label)
        .expect("label_of names an agent of AGENTS");
    AgentDef {
        id: xherd_core::new_id(),
        name: format!("{SOURCE}-{label}"),
        description: description.to_string(),
        version: 1,
        runtime: String::new(),
        tier: *tier,
        models: BTreeMap::new(),
        fallback_runtime: None,
        autonomy: None,
        permission_mode: None,
        instructions: Some(instructions.to_string()),
        job_token_budget: None,
        sensitive_paths: vec![],
        max_diff_lines: None,
        skills: vec![],
        provider: None,
        mcp_tools: vec![],
        // No limit of its own: `maxConcurrentJobs` is the one that counts.
        max_live_jobs: MAX_LIVE_JOBS,
        created_at: now,
        updated_at: now,
        archived_at: None,
        source: Some(SOURCE.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_agents_have_their_tiers() {
        for (label, tier) in [
            ("architect", Tier::High),
            ("coder", Tier::Medium),
            ("reviewer", Tier::High),
            ("helper", Tier::Low),
        ] {
            assert_eq!(definition(label, 0).tier, tier, "{label}");
        }
    }

    #[test]
    fn every_stage_of_every_built_in_flow_has_a_valid_agent() {
        for (name, flow) in &xherd_flow::builtin().flows {
            for s in &flow.stages {
                let label =
                    label_of(&s.id).unwrap_or_else(|| panic!("{name}/{}: no built-in agent", s.id));
                xherd_core::agent_def::check(&mut definition(label, 0)).unwrap();
            }
        }
    }
}
