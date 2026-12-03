//! Token usage report for the Usage page: tokens per day, and the jobs and
//! saved agents that used the most over a period (rows of the `budgets` table
//! under `all`, `job:<job name>` and `agent:<id>`).

use std::collections::BTreeMap;

use serde_json::{Value, json};
use xherd_core::usage::day;

use crate::{ActionError, Daemon};

/// Longest lists of jobs and agents in the report.
const TOP: usize = 10;

/// Sorted by tokens (most first) then name, cut to [`TOP`].
fn top(sums: BTreeMap<String, u64>) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = sums.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.truncate(TOP);
    v
}

impl Daemon {
    /// `GET /usage` (R3): `days` dates ending today (UTC), oldest first and
    /// zero-filled, with the period total, today's tokens, the daily budget,
    /// and the top jobs and agents with their share of the period total. A
    /// job's `lifetime` is its total while the job exists, else `null`.
    pub async fn usage_report(&self, days: u32) -> Result<Value, ActionError> {
        let io = |e: xherd_store::StoreError| ActionError {
            code: "store",
            message: e.to_string(),
        };
        let now = self.clock.now();
        let dates: Vec<String> = (0..i64::from(days.clamp(1, 366)))
            .rev()
            .map(|i| day(now - i * 86_400_000))
            .collect();
        let since = &dates[0];

        let mut per_day: BTreeMap<String, u64> = BTreeMap::new();
        for (scope, d, t) in self.store.usage_since("all", since).await.map_err(io)? {
            if scope == "all" {
                *per_day.entry(d).or_default() += t;
            }
        }
        let days_json: Vec<Value> = dates
            .iter()
            .map(|d| json!({"day": d, "tokens": per_day.get(d).copied().unwrap_or(0)}))
            .collect();
        let total: u64 = per_day.values().sum();
        let today = dates.last().and_then(|d| per_day.get(d)).copied();
        let share = |t: u64| {
            if total == 0 {
                0.0
            } else {
                t as f64 / total as f64
            }
        };

        let sums = |rows: Vec<(String, String, u64)>, prefix: &str| {
            let mut m: BTreeMap<String, u64> = BTreeMap::new();
            for (scope, _, t) in rows {
                if let Some(k) = scope.strip_prefix(prefix) {
                    *m.entry(k.to_string()).or_default() += t;
                }
            }
            m
        };

        let live: BTreeMap<String, u64> = self
            .store
            .list_jobs()
            .await
            .map_err(io)?
            .into_iter()
            .map(|j| (j.name.clone(), j.tokens_total()))
            .collect();
        let job_rows = self.store.usage_since("job:", since).await.map_err(io)?;
        let jobs: Vec<Value> = top(sums(job_rows, "job:"))
            .into_iter()
            .map(|(name, t)| {
                json!({
                    "name": name,
                    "tokens": t,
                    "share": share(t),
                    "lifetime": live.get(&name),
                })
            })
            .collect();

        let defs: BTreeMap<String, (String, String)> = self
            .store
            .list_agent_defs()
            .await
            .map_err(io)?
            .into_iter()
            .map(|a| {
                let l = xherd_core::agent_def::label(&a.name, a.source.as_deref()).to_string();
                (a.id, (a.name, l))
            })
            .collect();
        let agent_rows = self.store.usage_since("agent:", since).await.map_err(io)?;
        let agents: Vec<Value> = top(sums(agent_rows, "agent:"))
            .into_iter()
            .map(|(id, t)| {
                let (name, label) = defs.get(&id).cloned().unwrap_or((id.clone(), id.clone()));
                json!({"id": id, "name": name, "label": label, "tokens": t, "share": share(t)})
            })
            .collect();

        Ok(json!({
            "days": days_json,
            "total": total,
            "today": today.unwrap_or(0),
            "dailyBudget": self.settings.get().daily_token_budget,
            "jobs": jobs,
            "agents": agents,
        }))
    }
}
