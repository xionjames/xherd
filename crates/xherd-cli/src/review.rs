//! Reading and answering jobs from the terminal (issue #379): `xherd show`,
//! `inbox`, `wait`, `allow` and `deny`.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{Client, gate_summary};

/// `text` safe for a terminal (R14): newlines and tabs stay, the `\r` of
/// `\r\n` goes, and every other control character or bidirectional override
/// is written as a visible escape.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.replace("\r\n", "\n").chars() {
        let bidi = matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}')
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if bidi || (c.is_control() && c != '\n' && c != '\t') {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

/// Job-written text after a label: cleaned, later lines indented.
fn inline(v: &Value) -> String {
    clean(v.as_str().unwrap_or("")).replace('\n', "\n  ")
}

/// Job-written text on lines of its own, every one indented so it cannot pass
/// for a line of xherd's.
fn block(out: &mut String, indent: &str, text: &str) {
    for line in clean(text).split('\n') {
        out.push_str(indent);
        out.push_str(line);
        out.push('\n');
    }
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// A query value, percent-encoded (`/` stays).
fn query(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `xherd show <job>` (R1–R4, R10): exit 0, or 2 when something could not
/// be read.
pub fn show(c: &Client, job: &str, json: bool) -> i32 {
    let v = match c.call("GET", &format!("/jobs/{job}"), None) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("xherd show: {}", clean(&e));
            return 2;
        }
    };
    if !v["job"].is_object() {
        eprintln!("xherd show: {UNREADABLE}");
        return 2;
    }
    let j = &v["job"];
    let mut code = 0;

    let mut documents = Vec::new();
    if j["gate"]["kind"] == "docs" {
        for f in list(&j["gate"]["files"]) {
            let path = f["path"].as_str().unwrap_or("");
            match c.call(
                "GET",
                &format!("/jobs/{job}/file?path={}", query(path)),
                None,
            ) {
                Ok(d) => documents
                    .push(json!({"path": d["path"], "text": d["text"], "sha256": d["sha256"]})),
                Err(e) => {
                    eprintln!("xherd show: {}: {}", clean(path), clean(&e));
                    code = 2;
                }
            }
        }
    }

    // A permission card gets its whole input; an older daemon has no route
    // for it, and then the card keeps its summary only.
    let cards: Vec<Value> = list(&j["waiting"])
        .map(|w| {
            let mut card = w.clone();
            if w["kind"] == "permission" {
                let id = w["id"].as_str().unwrap_or("");
                let path = format!("/jobs/{job}/permissions/{id}");
                match c.request(&c.agent, "GET", &path, None) {
                    Ok((200, p)) if !p["input"].is_null() => card["input"] = p["input"].clone(),
                    Ok((200, _)) => card["inputError"] = UNREADABLE.into(),
                    Ok((405, _)) => card["inputError"] = "the daemon is older than this CLI".into(),
                    Ok((_, e)) => {
                        card["inputError"] = e["error"].as_str().unwrap_or("request failed").into();
                    }
                    Err(e) => card["inputError"] = e.into(),
                }
            }
            card
        })
        .collect();

    let error = failure(j, &v["events"]);
    if json {
        let mut head = serde_json::Map::new();
        for k in [
            "name",
            "status",
            "flow",
            "stage",
            "statusSince",
            "blockReason",
            "lastMessage",
            "mcpWarning",
        ] {
            head.insert(k.into(), j[k].clone());
        }
        head.insert("error".into(), error.into());
        println!(
            "{}",
            json!({"job": head, "gate": j["gate"], "documents": documents, "cards": cards})
        );
    } else {
        print!("{}", render(j, error.as_deref(), &documents, &cards));
    }
    code
}

/// Whether a job waits for the user (R11): the web Inbox's rule, `needsYou` in
/// `ui/src/lib/format.ts`, plus a waiting card (`waitingAgents` in
/// `attention.svelte.ts`). Change them together.
fn needs_user(j: &Value) -> bool {
    let status = j["status"].as_str().unwrap_or("");
    let at_gate = j["gate"].is_object()
        && j["autoApprovePending"] != true
        && !matches!(status, "running" | "cancelled" | "done");
    matches!(status, "waiting-input" | "blocked") || at_gate || list(&j["waiting"]).next().is_some()
}

/// A job that needs the user, as an inbox item: its cards' summaries, else
/// the gate, else what it last said or why it is blocked.
fn job_item(j: &Value) -> Value {
    let cards: Vec<&Value> = list(&j["waiting"]).collect();
    let summaries: Vec<&str> = cards.iter().filter_map(|w| w["summary"].as_str()).collect();
    let text = if !cards.is_empty() {
        summaries.join("; ")
    } else if j["gate"].is_object() {
        gate_summary(&j["gate"])
    } else {
        let key = if j["status"] == "blocked" {
            "blockReason"
        } else {
            "lastMessage"
        };
        j[key].as_str().unwrap_or("").into()
    };
    let text = match text.trim() {
        "" if j["status"] == "blocked" => "blocked".into(),
        "" => "waiting for input".into(),
        _ => text,
    };
    let since = cards
        .iter()
        .filter_map(|w| w["since"].as_u64())
        .min()
        .or_else(|| j["statusSince"].as_u64());
    json!({"kind": "job", "name": j["name"], "title": j["name"], "status": j["status"],
        "since": since, "text": text})
}

/// `xherd inbox` (R11): jobs that need the user and TODOs that are due or
/// whose check failed, oldest first. Exit 0, or 2 when they cannot be read.
pub fn inbox(c: &Client, json: bool) -> i32 {
    let read = || -> Result<(Value, Value), String> {
        let jobs = c.call("GET", "/jobs", None)?;
        let todos = c.call("GET", "/todos", None)?;
        if !jobs["jobs"].is_array() || !todos["todos"].is_array() {
            return Err(UNREADABLE.into());
        }
        Ok((jobs, todos))
    };
    let (jobs, todos) = match read() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("xherd inbox: {}", clean(&e));
            return 2;
        }
    };
    let todos = list(&todos["todos"])
        .filter(|t| t["status"] == "due" || t["status"] == "error")
        .map(|t| {
            let failed = if t["status"] == "error" {
                t["lastCheck"]["summary"].as_str()
            } else {
                None
            };
            json!({"kind": "todo", "id": t["id"], "title": t["title"], "status": t["status"],
                "since": t["due"], "text": failed.unwrap_or("")})
        });
    let mut items: Vec<Value> = list(&jobs["jobs"])
        .filter(|j| needs_user(j))
        .map(job_item)
        .chain(todos)
        .collect();
    items.sort_by_key(|i| i["since"].as_u64());
    if json {
        println!("{}", json!({"items": items}));
    } else if items.is_empty() {
        println!("nothing needs you");
    } else {
        for i in &items {
            println!("{}", item_line(i));
        }
    }
    0
}

fn item_line(i: &Value) -> String {
    let status = inline(&i["status"]);
    let text = inline(&i["text"]);
    if i["kind"] == "job" {
        return format!("job {} ({status}): {text}", inline(&i["name"]));
    }
    let sep = if text.is_empty() { "" } else { ": " };
    format!(
        "todo {} ({status}): {}{sep}{text}",
        inline(&i["id"]),
        inline(&i["title"])
    )
}

/// A 200 answer without what was asked for: cut short, or over the body limit.
const UNREADABLE: &str = "the daemon's answer could not be read";

/// How long `wait` puts up with no answer or a 5xx, so a daemon restart is
/// ridden out.
const UNREACHABLE_AFTER: Duration = Duration::from_secs(30);

/// `xherd wait <job>` (R12): polls until the job needs the user (exit 0) or
/// ends (5), `timeout` passes (4), the daemon stays unreachable (3) or it
/// refuses (2).
pub fn wait(c: &Client, job: &str, timeout: Option<u64>, json: bool) -> i32 {
    // A limit past what the clock holds is no limit.
    let deadline = timeout.and_then(|s| Instant::now().checked_add(Duration::from_secs(s)));
    // A daemon that hangs must not hold the command much past its limits.
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(1)))
        .timeout_global(Some(Duration::from_secs(
            timeout.unwrap_or(10).clamp(1, 10),
        )))
        .build()
        .new_agent();
    let report = |code: i32, status: &Value, result: &str, text: &str| {
        if json {
            println!(
                "{}",
                json!({"job": job, "status": status, "result": result, "text": text})
            );
        } else {
            let status = status.as_str().map_or("unknown".into(), clean);
            let text = clean(text).replace('\n', " ");
            println!("job {} ({status}): {text}", clean(job));
        }
        code
    };
    let mut status = Value::Null;
    let mut failing_since = None;
    loop {
        let asked = Instant::now();
        let failure = match c.request(&agent, "GET", &format!("/jobs/{job}"), None) {
            Ok((200, v)) if v["job"].is_object() => {
                failing_since = None;
                let j = &v["job"];
                status = j["status"].clone();
                if matches!(
                    status.as_str(),
                    Some("done" | "cancelled" | "error" | "paused")
                ) {
                    return report(5, &status, "ended", "ended");
                }
                if needs_user(j) {
                    let text = job_item(j)["text"].as_str().unwrap_or("").to_string();
                    return report(0, &status, "needs-you", &text);
                }
                None
            }
            Ok((200, _)) => Some(UNREADABLE.into()),
            Ok((code, v)) if code < 500 => {
                let e = v["error"].as_str().unwrap_or("request failed");
                eprintln!("xherd wait: {}", clean(e));
                return 2;
            }
            Ok((code, _)) => Some(format!("the daemon answered {code}")),
            Err(e) => Some(e),
        };
        if let Some(e) = failure
            && failing_since.get_or_insert(asked).elapsed() >= UNREACHABLE_AFTER
        {
            return report(3, &status, "unreachable", &e);
        }
        let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        if left.is_some_and(|l| l.is_zero()) {
            return report(4, &status, "timeout", "timed out");
        }
        let pause = Duration::from_secs(2);
        std::thread::sleep(left.map_or(pause, |l| l.min(pause)));
    }
}

/// Whether this runs inside a job, where only the user's commands that answer
/// it are refused (R9). A guard of the CLI, not a security boundary.
pub fn in_job() -> bool {
    std::env::var("XHERD_ENV").is_ok_and(|v| v == "1")
        || std::env::var_os("XHERD_JOB_TOKEN").is_some_and(|v| !v.is_empty())
}

/// `xherd allow <job> <id>` and `xherd deny <job> [<id>]` (R5–R8): answers a
/// waiting permission request and prints it. Exit 0, or 2 when refused.
pub fn answer(c: &Client, job: &str, id: Option<&str>, answer: &str) -> i32 {
    let (verb, done) = match answer {
        "allow" => ("allow", "allowed"),
        "allow-always" => ("allow", "allowed (always)"),
        _ => ("deny", "denied"),
    };
    match send_answer(c, job, id, answer) {
        Ok(request) => {
            println!("{done} {request}");
            0
        }
        Err(e) => {
            eprintln!("xherd {verb}: {}", clean(&e));
            2
        }
    }
}

/// Posts the answer and returns the line naming the request. An id that does
/// not wait is still posted: the daemon says why it is refused.
fn send_answer(c: &Client, job: &str, id: Option<&str>, answer: &str) -> Result<String, String> {
    let v = c.call("GET", &format!("/jobs/{job}"), None)?;
    let requests: Vec<&Value> = list(&v["job"]["waiting"])
        .filter(|w| w["kind"] == "permission")
        .collect();
    let line = |w: &Value| {
        format!(
            "{} ({}): {}",
            inline(&w["id"]),
            inline(&w["tool"]),
            inline(&w["summary"])
        )
    };
    let (id, request) = match id {
        Some(id) => {
            let card = requests.iter().find(|w| w["id"] == id);
            (id, card.map_or_else(|| clean(id), |w| line(w)))
        }
        None => match requests[..] {
            [w] => (w["id"].as_str().unwrap_or(""), line(w)),
            [] => return Err("no permission request is waiting".into()),
            _ => {
                let all: Vec<String> = requests.iter().map(|w| line(w)).collect();
                return Err(format!(
                    "several requests are waiting, name one:\n{}",
                    all.join("\n")
                ));
            }
        },
    };
    c.call(
        "POST",
        &format!("/jobs/{job}/permissions/{id}"),
        Some(json!({"answer": answer, "from": "cli"})),
    )?;
    Ok(request)
}

/// Why a job in `error` failed: what its newest `start-failed`, `setup-failed`
/// or `session-lost` event says (events come newest first).
fn failure(j: &Value, events: &Value) -> Option<String> {
    if j["status"] != "error" {
        return None;
    }
    let event = list(events).find(|e| {
        matches!(
            e["kind"].as_str(),
            Some("start-failed" | "setup-failed" | "session-lost")
        )
    })?;
    let p = &event["payload"];
    if event["kind"] == "session-lost" {
        return Some("the session was lost".into());
    }
    if event["kind"] == "start-failed" {
        return p["error"].as_str().map(String::from);
    }
    let s = &j["setup"];
    let mut text = format!(
        "setup step {} of {} ({}) failed: {}",
        s["index"].as_u64().unwrap_or(0),
        s["total"].as_u64().unwrap_or(0),
        p["step"].as_str().unwrap_or(""),
        p["why"].as_str().unwrap_or("")
    );
    if let Some(o) = s["output"].as_str() {
        text.push('\n');
        text.push_str(o);
    }
    Some(text)
}

fn render(j: &Value, error: Option<&str>, documents: &[Value], cards: &[Value]) -> String {
    let name = inline(&j["name"]);
    let mut out = format!(
        "job: {name}\nstatus: {}\nflow: {}\nstage: {}\n",
        inline(&j["status"]),
        j["flow"].as_str().map_or("-".into(), clean),
        j["stage"].as_str().map_or("-".into(), clean),
    );
    if j["blockReason"].is_string() {
        out += &format!("blocked: {}\n", inline(&j["blockReason"]));
    }
    if let Some(e) = error {
        out.push_str("error:\n");
        block(&mut out, "  ", e);
    }
    if j["mcpWarning"].is_string() {
        out += &format!("mcp warning: {}\n", inline(&j["mcpWarning"]));
    }
    gate(&mut out, &name, j, documents, cards.is_empty());
    for card in cards {
        render_card(&mut out, &name, card);
    }
    out
}

/// The open gate, or the last message of a job that waits with none (R2, R3).
fn gate(out: &mut String, name: &str, j: &Value, documents: &[Value], no_cards: bool) {
    let g = &j["gate"];
    let needs_human = |out: &mut String| {
        if g["needsHuman"].is_string() {
            *out += &format!("needs a human: {}\n", inline(&g["needsHuman"]));
        }
    };
    let send = format!("answer: xherd send {name} \"…\"\n");
    match g["kind"].as_str() {
        Some("docs") => {
            *out += &format!("\ngate: {} documents\n", inline(&g["stage"]));
            needs_human(out);
            for (key, label) in [("questions", "open questions"), ("asked", "asked")] {
                if list(&g[key]).next().is_some() {
                    *out += &format!("{label}:\n");
                    for q in list(&g[key]) {
                        *out += &format!("- {}\n", inline(q));
                    }
                }
            }
            for d in documents {
                *out += &format!("\n----- {} -----\n", inline(&d["path"]));
                block(out, "  ", d["text"].as_str().unwrap_or(""));
            }
        }
        Some("commit") => {
            *out += &format!(
                "\ngate: commit {}: {}\n",
                inline(&g["id"]),
                inline(&g["subject"])
            );
            needs_human(out);
            if let Some(m) = g["message"].as_str() {
                out.push_str("message:\n");
                block(out, "  ", m);
            }
            out.push_str("files:\n");
            for f in list(&g["files"]) {
                *out += &format!("  {}\n", inline(f));
            }
            *out += &format!("see the changes: xherd diff {name}\n");
        }
        Some("question") => {
            out.push_str("\nquestion:\n");
            block(out, "  ", g["text"].as_str().unwrap_or(""));
            *out += &send;
        }
        Some("flow-pick") => {
            let flow = inline(&g["flow"]);
            *out += &format!("\ngate: flow choice: {flow}\n");
            block(out, "  ", g["reason"].as_str().unwrap_or(""));
            *out += &format!("choose: xherd pick-flow {name} {flow}\n");
        }
        Some(k @ ("pr-triage" | "pr-replies")) => {
            let what = if k == "pr-triage" {
                "pull request comment(s) to triage"
            } else {
                "reply(ies) to pull request comments"
            };
            *out += &format!(
                "\n{} {what}: answer in the web UI\n",
                g["count"].as_u64().unwrap_or(0)
            );
        }
        Some(k) => *out += &format!("\ngate: {}\n", clean(k)),
        None if no_cards && j["status"] == "waiting-input" => {
            if let Some(m) = j["lastMessage"].as_str() {
                out.push_str("\nlast message:\n");
                block(out, "  ", m);
                *out += &send;
            }
        }
        None => {}
    }
}

/// A waiting permission request or question card (R4, R10).
fn render_card(out: &mut String, name: &str, card: &Value) {
    let id = inline(&card["id"]);
    if card["kind"] == "question" {
        *out += &format!("\nquestion {id}\n");
        for q in list(&card["questions"]) {
            let header = inline(&q["header"]);
            let sep = if header.is_empty() { "" } else { ": " };
            let many = if q["multiSelect"] == true {
                " (several may be chosen)"
            } else {
                ""
            };
            *out += &format!("  {header}{sep}{}{many}\n", inline(&q["question"]));
            for o in list(&q["options"]) {
                *out += &format!("    - {}", inline(&o["label"]));
                if o["description"].as_str().is_some_and(|d| !d.is_empty()) {
                    *out += &format!(": {}", inline(&o["description"]));
                }
                out.push('\n');
            }
        }
        out.push_str("answer in the web UI or the terminal\n");
        return;
    }
    *out += &format!("\npermission {id} ({})\n", inline(&card["tool"]));
    match card.get("input") {
        Some(input) => render_input(out, input),
        None => {
            block(out, "  ", card["summary"].as_str().unwrap_or(""));
            *out += &format!(
                "the full input is unavailable: {}\n",
                inline(&card["inputError"])
            );
        }
    }
    if card["answerable"] != true {
        out.push_str("answer in the job's terminal\n");
        return;
    }
    let offered: Vec<&str> = list(&card["options"]).filter_map(Value::as_str).collect();
    *out += &format!("answers: {}\n", clean(&offered.join(", ")));
    // At the margin: the input above is indented, so it cannot fake these.
    *out += &format!("xherd allow {name} {id}\n");
    if offered.contains(&"allow-always") {
        *out += &format!("xherd allow {name} {id} --always\n");
    }
    *out += &format!("xherd deny {name} {id}\n");
}

/// The whole tool input: a command as it is, then its other fields; any
/// other input as indented JSON.
fn render_input(out: &mut String, input: &Value) {
    let command = input
        .as_object()
        .and_then(|o| Some((o, o.get("command")?.as_str()?)));
    match command {
        Some((fields, command)) => {
            block(out, "  ", command);
            for (k, v) in fields.iter().filter(|(k, _)| *k != "command") {
                let v = v.as_str().map_or_else(|| v.to_string(), String::from);
                block(out, "  ", &format!("{k}: {v}"));
            }
        }
        None => block(out, "  ", &format!("{input:#}")),
    }
}
