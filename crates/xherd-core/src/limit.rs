//! A runtime's usage limit (#280): what a job keeps when it moved to another
//! runtime (R4) or waits for the limit to reset (R6).

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::job::Millis;

const MINUTE: Millis = 60_000;
const DAY_SECS: i64 = 86_400;
/// Added to a reset time the runtime printed, so the retry lands after it.
const MARGIN: Millis = MINUTE;
/// A matched line kept in the event is cut to this many characters.
const LINE_MAX: usize = 200;

/// The job moved from `from` to `to` because `from` hit its limit (R4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitMove {
    pub from: String,
    pub to: String,
    pub at: Millis,
}

/// The job is paused until `retry_at`, when `runtime`'s limit should be over
/// (R6). `reset_from_banner` is false when the time is the configured retry
/// wait, not a reset time the runtime printed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitWait {
    pub runtime: String,
    pub retry_at: Millis,
    #[serde(default)]
    pub reset_from_banner: bool,
}

/// How a captured reset text is read (the closed set of a manifest's
/// `limitReset.format`; xherd-plugin maps its own enum onto this one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetFormat {
    /// `3pm`, `3:30 pm`: local time of day, next occurrence.
    Clock12,
    /// `15:30`: local time of day, next occurrence.
    Clock24,
    /// Seconds since the epoch.
    Epoch,
    /// `2h 15m`: from now.
    Duration,
}

/// A limit banner found on the screen (R1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The matched line, trimmed and cut: for the event, never a notification.
    pub line: String,
    /// When the banner says the limit resets, if it did and it parsed.
    pub reset_at: Option<Millis>,
}

/// What to do about a limit (R4, R5, R6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Switch { to: String },
    Wait { retry_at: Millis, from_banner: bool },
}

/// What `decide` needs to know about the job and the settings.
#[derive(Debug, Clone)]
pub struct Facts<'a> {
    /// The runtime that hit the limit.
    pub runtime: &'a str,
    /// `limitFallback[runtime]`.
    pub fallback_on: bool,
    /// The job already moved because of a limit (`Job.limit_move`).
    pub moved: bool,
    /// The current agent's `fallbackRuntime`.
    pub fallback: Option<&'a str>,
    /// The fallback runtime is installed and switched on (the caller checks).
    pub fallback_usable: bool,
    pub reset_at: Option<Millis>,
    /// The job resumed from a limit wait and hit the limit again.
    pub after_resume: bool,
    pub retry_minutes: u64,
    pub now: Millis,
}

/// Look for a limit banner in the pane's tail. `patterns` are the runtime's
/// `limitPatterns`; `reset` is its `limitReset` (regex with one capture group,
/// and how to read it). An invalid regex matches nothing (manifests are
/// checked at load). `utc_offset_secs` is the daemon's local offset, for
/// clock times.
pub fn scan(
    patterns: &[String],
    reset: Option<(&str, ResetFormat)>,
    screen: &str,
    now: Millis,
    utc_offset_secs: i64,
) -> Option<Hit> {
    let regexes: Vec<Regex> = patterns.iter().filter_map(|p| Regex::new(p).ok()).collect();
    let line = screen
        .lines()
        .rev()
        .find(|l| regexes.iter().any(|r| r.is_match(l)))?;
    let reset_at = reset.and_then(|(pattern, format)| {
        let re = Regex::new(pattern).ok()?;
        // The banner's own line first, then anywhere on the screen (the time
        // is often on the next line).
        let text = re
            .captures(line)
            .or_else(|| re.captures_iter(screen).last())?
            .get(1)?
            .as_str()
            .to_string();
        parse_reset(&text, format, now, utc_offset_secs)
    });
    Some(Hit {
        line: line.trim().chars().take(LINE_MAX).collect(),
        reset_at,
    })
}

/// Read the captured reset text into an instant in the future; `None` when it
/// does not parse or is not after `now`.
pub fn parse_reset(
    text: &str,
    format: ResetFormat,
    now: Millis,
    utc_offset_secs: i64,
) -> Option<Millis> {
    let text = text.trim().to_lowercase();
    let at = match format {
        ResetFormat::Clock12 => {
            let re = Regex::new(r"^(\d{1,2})(?::(\d{2}))?\s*(am|pm)$").ok()?;
            let c = re.captures(&text)?;
            let h: i64 = c[1].parse().ok()?;
            let m: i64 = c.get(2).map_or(Some(0), |m| m.as_str().parse().ok())?;
            if !(1..=12).contains(&h) || m > 59 {
                return None;
            }
            let h = h % 12 + if &c[3] == "pm" { 12 } else { 0 };
            next_clock(h, m, now, utc_offset_secs)
        }
        ResetFormat::Clock24 => {
            let re = Regex::new(r"^(\d{1,2}):(\d{2})$").ok()?;
            let c = re.captures(&text)?;
            let (h, m): (i64, i64) = (c[1].parse().ok()?, c[2].parse().ok()?);
            if h > 23 || m > 59 {
                return None;
            }
            next_clock(h, m, now, utc_offset_secs)
        }
        ResetFormat::Epoch => text.parse::<i64>().ok()?.checked_mul(1000)?,
        ResetFormat::Duration => {
            let re = Regex::new(r"(\d+)\s*([dhms])").ok()?;
            let mut secs: i64 = 0;
            let mut seen = false;
            for c in re.captures_iter(&text) {
                let n: i64 = c[1].parse().ok()?;
                let unit = match &c[2] {
                    "d" => DAY_SECS,
                    "h" => 3600,
                    "m" => 60,
                    _ => 1,
                };
                secs = secs.checked_add(n.checked_mul(unit)?)?;
                seen = true;
            }
            if !seen {
                return None;
            }
            now.checked_add(secs.checked_mul(1000)?)?
        }
    };
    (at > now).then_some(at)
}

/// The next time the local clock shows `h:m`: today, or tomorrow when that is
/// already past.
fn next_clock(h: i64, m: i64, now: Millis, utc_offset_secs: i64) -> Millis {
    let local_day_start = (now / 1000 + utc_offset_secs).div_euclid(DAY_SECS) * DAY_SECS;
    let at = (local_day_start - utc_offset_secs + h * 3600 + m * 60) * 1000;
    if at > now { at } else { at + DAY_SECS * 1000 }
}

/// When to retry, and whether the time came from the banner. The banner's
/// reset time (plus a margin) when it is in the future, else `now` plus
/// `retry_minutes`. After a resume that hit the limit again the wait is never
/// shorter than `retry_minutes`, so a job cannot loop faster than that (R6).
pub fn retry_at(
    reset_at: Option<Millis>,
    after_resume: bool,
    retry_minutes: u64,
    now: Millis,
) -> (Millis, bool) {
    let floor = now.saturating_add((retry_minutes as Millis).saturating_mul(MINUTE));
    match reset_at.filter(|r| *r > now) {
        Some(r) => {
            let at = r.saturating_add(MARGIN);
            if after_resume && at < floor {
                (floor, false)
            } else {
                (at, true)
            }
        }
        None => (floor, false),
    }
}

/// Switch to the fallback runtime, or wait for the limit to reset (R4-R6).
pub fn decide(f: &Facts) -> Action {
    if f.fallback_on
        && !f.moved
        && f.fallback_usable
        && let Some(to) = f.fallback.filter(|to| *to != f.runtime)
    {
        return Action::Switch { to: to.to_string() };
    }
    let (retry_at, from_banner) = retry_at(f.reset_at, f.after_resume, f.retry_minutes, f.now);
    Action::Wait {
        retry_at,
        from_banner,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-01-15 12:00:00 UTC.
    const NOW: Millis = 1_768_478_400_000;
    const H: Millis = 3_600_000;

    fn facts() -> Facts<'static> {
        Facts {
            runtime: "claude-code",
            fallback_on: true,
            moved: false,
            fallback: Some("opencode"),
            fallback_usable: true,
            reset_at: None,
            after_resume: false,
            retry_minutes: 30,
            now: NOW,
        }
    }

    fn wait(retry_at: Millis, from_banner: bool) -> Action {
        Action::Wait {
            retry_at,
            from_banner,
        }
    }

    #[test]
    fn decide_table() {
        assert_eq!(
            decide(&facts()),
            Action::Switch {
                to: "opencode".into()
            }
        );
        let off = Facts {
            fallback_on: false,
            ..facts()
        };
        let none = Facts {
            fallback: None,
            ..facts()
        };
        let same = Facts {
            fallback: Some("claude-code"),
            ..facts()
        };
        let unusable = Facts {
            fallback_usable: false,
            ..facts()
        };
        let moved = Facts {
            moved: true,
            ..facts()
        };
        for f in [off, none, same, unusable, moved] {
            assert_eq!(decide(&f), wait(NOW + 30 * MINUTE, false));
        }
    }

    #[test]
    fn retry_uses_the_banner_time_with_a_margin() {
        let f = Facts {
            fallback_on: false,
            reset_at: Some(NOW + H),
            ..facts()
        };
        assert_eq!(decide(&f), wait(NOW + H + MARGIN, true));
    }

    #[test]
    fn a_banner_time_in_the_past_is_ignored() {
        assert_eq!(
            retry_at(Some(NOW - 1), false, 30, NOW),
            (NOW + 30 * MINUTE, false)
        );
    }

    #[test]
    fn after_a_resume_the_wait_is_at_least_the_retry_interval() {
        // The banner says 5 minutes; the floor is 30.
        assert_eq!(
            retry_at(Some(NOW + 5 * MINUTE), true, 30, NOW),
            (NOW + 30 * MINUTE, false)
        );
        // A later banner time is kept.
        assert_eq!(
            retry_at(Some(NOW + 2 * H), true, 30, NOW),
            (NOW + 2 * H + MARGIN, true)
        );
        // First time, the early banner time wins.
        assert_eq!(
            retry_at(Some(NOW + 5 * MINUTE), false, 30, NOW),
            (NOW + 5 * MINUTE + MARGIN, true)
        );
    }

    #[test]
    fn clock_times_are_the_next_occurrence_in_local_time() {
        // UTC: now is 12:00. 3pm is today, 9am is tomorrow.
        assert_eq!(
            parse_reset("3pm", ResetFormat::Clock12, NOW, 0),
            Some(NOW + 3 * H)
        );
        assert_eq!(
            parse_reset("9am", ResetFormat::Clock12, NOW, 0),
            Some(NOW + 21 * H)
        );
        assert_eq!(
            parse_reset("3:30 PM", ResetFormat::Clock12, NOW, 0),
            Some(NOW + 3 * H + 30 * MINUTE)
        );
        assert_eq!(
            parse_reset("12am", ResetFormat::Clock12, NOW, 0),
            Some(NOW + 12 * H)
        );
        assert_eq!(
            parse_reset("12pm", ResetFormat::Clock12, NOW, 0),
            Some(NOW + 24 * H)
        );
        assert_eq!(
            parse_reset("15:30", ResetFormat::Clock24, NOW, 0),
            Some(NOW + 3 * H + 30 * MINUTE)
        );
        // UTC+2: local now is 14:00, so 3pm is one hour away.
        assert_eq!(
            parse_reset("3pm", ResetFormat::Clock12, NOW, 7200),
            Some(NOW + H)
        );
        // UTC-5: local now is 07:00, so 3pm is eight hours away.
        assert_eq!(
            parse_reset("3pm", ResetFormat::Clock12, NOW, -18000),
            Some(NOW + 8 * H)
        );
    }

    #[test]
    fn epoch_and_duration() {
        assert_eq!(
            parse_reset("1768482000", ResetFormat::Epoch, NOW, 0),
            Some(NOW + H)
        );
        assert_eq!(parse_reset("1768400000", ResetFormat::Epoch, NOW, 0), None);
        assert_eq!(
            parse_reset("2h 15m", ResetFormat::Duration, NOW, 0),
            Some(NOW + 2 * H + 15 * MINUTE)
        );
        assert_eq!(
            parse_reset("45m", ResetFormat::Duration, NOW, 0),
            Some(NOW + 45 * MINUTE)
        );
        assert_eq!(
            parse_reset("1d", ResetFormat::Duration, NOW, 0),
            Some(NOW + 24 * H)
        );
    }

    #[test]
    fn unparseable_gives_none() {
        for (t, f) in [
            ("soon", ResetFormat::Clock12),
            ("13pm", ResetFormat::Clock12),
            ("0am", ResetFormat::Clock12),
            ("3:75pm", ResetFormat::Clock12),
            ("25:00", ResetFormat::Clock24),
            ("3pm", ResetFormat::Clock24),
            ("abc", ResetFormat::Epoch),
            ("", ResetFormat::Duration),
            ("later", ResetFormat::Duration),
        ] {
            assert_eq!(parse_reset(t, f, NOW, 0), None, "{t} as {f:?}");
        }
    }

    fn pats() -> Vec<String> {
        vec!["(?i)usage limit reached".into()]
    }

    #[test]
    fn scan_finds_the_banner_and_its_reset_time() {
        let screen = "working…\nClaude usage limit reached. Your limit will reset at 3pm\n> ";
        let hit = scan(
            &pats(),
            Some((r"reset at (\d+(?:am|pm))", ResetFormat::Clock12)),
            screen,
            NOW,
            0,
        )
        .unwrap();
        assert_eq!(hit.reset_at, Some(NOW + 3 * H));
        assert!(hit.line.starts_with("Claude usage limit reached"));
    }

    #[test]
    fn scan_reads_the_time_from_another_line() {
        let screen = "Usage limit reached\nresets 15:30\n";
        let hit = scan(
            &pats(),
            Some((r"resets (\d+:\d+)", ResetFormat::Clock24)),
            screen,
            NOW,
            0,
        )
        .unwrap();
        assert_eq!(hit.reset_at, Some(NOW + 3 * H + 30 * MINUTE));
    }

    #[test]
    fn scan_without_a_reset_pattern_or_a_parse_has_no_time() {
        let screen = "usage limit reached, try later";
        assert_eq!(scan(&pats(), None, screen, NOW, 0).unwrap().reset_at, None);
        let reset = Some((r"at (\w+)", ResetFormat::Clock12));
        assert_eq!(scan(&pats(), reset, screen, NOW, 0).unwrap().reset_at, None);
    }

    #[test]
    fn scan_ignores_normal_output_and_bad_patterns() {
        assert_eq!(
            scan(&pats(), None, "all good\nthe limit is fine", NOW, 0),
            None
        );
        assert_eq!(
            scan(&["(".into()], None, "usage limit reached", NOW, 0),
            None
        );
        assert_eq!(scan(&[], None, "usage limit reached", NOW, 0), None);
    }

    #[test]
    fn the_matched_line_is_cut() {
        let screen = format!("usage limit reached {}", "x".repeat(500));
        assert_eq!(
            scan(&pats(), None, &screen, NOW, 0)
                .unwrap()
                .line
                .chars()
                .count(),
            LINE_MAX
        );
    }
}
