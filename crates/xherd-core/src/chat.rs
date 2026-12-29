//! The chat view's events and the mapper from a runtime transcript to them
//! (#202, R2, R3). Pure: no IO and no clock; the daemon's actor reads the
//! transcript, feeds lines to [`Mapper::line`], stamps `seq`/`at`/`end` and logs.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::job::Millis;

/// Longest `Tool.summary`, in characters.
const SUMMARY_MAX: usize = 120;
/// Longest raw line kept in an `Unknown` body.
const UNKNOWN_MAX: usize = 4096;
/// Longest tool result kept, in bytes.
const RESULT_MAX: usize = 4096;
/// The tool whose use is a question for the person.
pub const QUESTION_TOOL: &str = "AskUserQuestion";

/// One entry of a job's chat log. `end` is the transcript offset just after
/// the line the event came from (used to resume after a restart).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatEvent {
    pub seq: u64,
    pub at: Millis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
    /// The short name of the saved agent the session started with (#394 R1);
    /// `None` without one, and in older logs (R2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(flatten)]
    pub body: ChatBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ChatBody {
    User {
        text: String,
        source: Source,
    },
    Assistant {
        text: String,
    },
    Tool {
        id: String,
        name: String,
        summary: String,
        status: ToolStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Plan {
        items: Vec<PlanItem>,
    },
    /// Live only: never logged.
    Status {
        state: LiveState,
    },
    Notice {
        notice: NoticeKind,
        text: String,
    },
    Permission {
        id: String,
        tool: String,
        summary: String,
        options: Vec<PermOption>,
        state: Resolution,
    },
    Question {
        id: String,
        questions: Vec<Question>,
        answerable: bool,
        state: Resolution,
    },
    /// A line the mapper did not understand (raw cut to 4 KiB). Logged, never
    /// sent to clients.
    Unknown {
        raw: String,
    },
}

/// Who wrote a user message: the person, or a command xherd typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    User,
    Xherd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolStatus {
    Running,
    Ok,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiveState {
    Working,
    Idle,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoticeKind {
    NewSession,
    Resume,
    Ask,
    Compaction,
    /// The agent is waiting on something the chat cannot show or answer
    /// (a prompt only the terminal can take); the user opens the terminal.
    NeedsTerminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlanStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub text: String,
    pub status: PlanStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermOption {
    Allow,
    AllowAlways,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AnsweredFrom {
    Chat,
    Inbox,
    Terminal,
    /// `xherd allow` or `xherd deny` (R8).
    Cli,
}

/// How a permission or question card ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Resolution {
    Waiting,
    Answered {
        answer: String,
        from: AnsweredFrom,
    },
    /// Answered in the runtime's own prompt, or its result arrived with no
    /// xherd answer.
    InTerminal,
    TimedOut,
    Lost,
    /// The job's session ended first: the hook got no decision.
    SessionEnded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub question: String,
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub multi_select: bool,
    pub options: Vec<QuestionOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

/// What a later `tool_result` needs to re-emit a tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolMeta {
    pub name: String,
    pub summary: String,
    pub path: Option<String>,
}

/// Turns transcript lines into chat bodies. It remembers the tool and
/// question ids that are in the log, so a later `tool_result` can update
/// them (and is dropped when its id is not known).
#[derive(Debug, Clone, Default)]
pub struct Mapper {
    /// Prefix of the commands xherd types (`/xherd:`), to tell them from the
    /// person's own messages.
    pub prefix: Option<String>,
    pub tools: BTreeMap<String, ToolMeta>,
    pub questions: BTreeMap<String, Vec<Question>>,
    /// Which transcript format [`Mapper::line`] reads.
    pub format: Format,
    /// `acp`: the agent's message text so far, held until the next update of
    /// another kind or [`Mapper::flush`].
    pending: String,
}

/// The transcript formats the mapper reads (the core side of the runtime
/// manifest's `chat.format`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Format {
    /// `claude-jsonl`: Claude Code's session transcript.
    #[default]
    Claude,
    /// `codex-jsonl`: Codex's rollout file.
    Codex,
    /// `session/update` payloads of an ACP session, one JSON object per call
    /// (the `update` member).
    Acp,
}

impl Mapper {
    pub fn new(prefix: Option<String>) -> Mapper {
        Mapper {
            prefix,
            ..Mapper::default()
        }
    }

    /// A mapper for another transcript format.
    pub fn with_format(prefix: Option<String>, format: Format) -> Mapper {
        Mapper {
            format,
            ..Mapper::new(prefix)
        }
    }

    /// The bodies one transcript line gives (none for a line that is not
    /// chat).
    pub fn line(&mut self, line: &str) -> Vec<ChatBody> {
        match self.format {
            Format::Claude => claude::map(line, self),
            Format::Codex => codex::map(line, self),
            Format::Acp => acp::map(line, self),
        }
    }

    /// The agent message held back so far (ACP sends it in chunks), at the
    /// end of a prompt.
    pub fn flush(&mut self) -> Vec<ChatBody> {
        if self.pending.trim().is_empty() {
            self.pending.clear();
            return Vec::new();
        }
        vec![ChatBody::Assistant {
            text: std::mem::take(&mut self.pending),
        }]
    }

    /// Drops ids whose events were folded out of the log.
    pub fn forget<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        for id in ids {
            self.tools.remove(id);
            self.questions.remove(id);
        }
    }
}

/// One line for a tool call: `Edit src/a.rs`, `Bash: cargo test`, `Grep "pat"`,
/// else the tool name. At most 120 characters.
pub fn summary(tool: &str, input: &Value) -> String {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or("").trim();
    let line = match tool {
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "Read"
            if !text("file_path").is_empty() =>
        {
            format!("{tool} {}", text("file_path"))
        }
        "Bash" if !text("command").is_empty() => {
            format!("Bash: {}", text("command").lines().next().unwrap_or(""))
        }
        "Grep" if !text("pattern").is_empty() => format!("Grep \"{}\"", text("pattern")),
        _ => tool.to_string(),
    };
    cut(&line.replace('\n', " "), SUMMARY_MAX)
}

/// The part of the screen the dialog is drawn in: below the last `───` rule,
/// so text in the scrollback cannot pass for a question. All of it when there
/// is no rule.
fn dialog(screen: &str) -> &str {
    let mut from = 0;
    let mut at = 0;
    for line in screen.split_inclusive('\n') {
        at += line.len();
        let l = line.trim();
        if l.starts_with("───") && l.chars().all(|c| c == '─') {
            from = at;
        }
    }
    &screen[from..]
}

/// Whether the terminal screen shows the question `q`: its text (first 60
/// characters) and every option label, whitespace folded (R22). This and the
/// checks below come before answering with keys (R-518); they depend on the
/// TUI, so they live here with [`question_keys`].
pub fn question_on_screen(screen: &str, q: &Question) -> bool {
    let fold = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let screen = fold(dialog(screen));
    let text = fold(&q.question);
    let text: String = text.chars().take(60).collect();
    !text.is_empty()
        && screen.contains(&text)
        && q.options.iter().all(|o| screen.contains(&fold(&o.label)))
}

/// Whether the dialog's page is as it opens: the cursor on option 1 and no
/// box ticked, so the keys of [`question_keys`] do what they say.
pub fn question_untouched(screen: &str) -> bool {
    let d = dialog(screen);
    d.lines().any(|l| l.trim_start().starts_with("❯ 1. ")) && !d.contains("[✔]")
}

/// Whether the screen shows the dialog's last page (several questions), with
/// the cursor on `Submit answers`.
pub fn question_submit_on_screen(screen: &str) -> bool {
    dialog(screen)
        .lines()
        .any(|l| l.trim() == "❯ 1. Submit answers")
}

/// The keys that answer `q`'s page with the options `picks` (0-based); the
/// dialog has `several` questions or just this one. Empty when the question
/// does not take those picks: none, two on a single-select, one twice, or one
/// past the ninth.
///
/// A single-select takes the option's number. A multi-select takes the numbers
/// (they toggle), then `Right` to the next page, or for a lone question `Down`
/// to the `Submit` row (past the options and "Type something else") and
/// `Enter`.
pub fn question_keys(q: &Question, picks: &[usize], several: bool) -> Vec<String> {
    let n = q.options.len();
    let offered = !picks.is_empty()
        && (q.multi_select || picks.len() == 1)
        && picks
            .iter()
            .enumerate()
            .all(|(i, p)| *p < n.min(9) && !picks[..i].contains(p));
    if !offered {
        return Vec::new();
    }
    let mut keys: Vec<String> = picks.iter().map(|p| (p + 1).to_string()).collect();
    if q.multi_select {
        if several {
            keys.push("Right".into());
        } else {
            keys.extend(std::iter::repeat_n("Down".to_string(), n + 1));
            keys.push("Enter".into());
        }
    }
    keys
}

/// The first `max` bytes of `s`, cut at a character boundary.
fn head(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// `s` cut to `max` characters, ending in `…` when it was longer.
fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The `claude-jsonl` format: Claude Code's session transcript.
mod claude {
    use super::*;

    pub(super) fn map(line: &str, m: &mut Mapper) -> Vec<ChatBody> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return vec![unknown(line)];
        };
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
        if flag("isSidechain") || flag("isMeta") || flag("isCompactSummary") {
            return Vec::new();
        }
        if kind == "system" {
            return match v.get("subtype").and_then(Value::as_str) {
                Some("compact_boundary") => vec![ChatBody::Notice {
                    notice: NoticeKind::Compaction,
                    text: "Conversation compacted".to_string(),
                }],
                _ => Vec::new(),
            };
        }
        if !matches!(kind, "user" | "assistant") {
            return Vec::new();
        }
        let Some(content) = v.pointer("/message/content") else {
            return vec![unknown(line)];
        };
        let blocks: Vec<Value> = match content {
            Value::String(s) => vec![serde_json::json!({"type": "text", "text": s})],
            Value::Array(a) => a.clone(),
            _ => return vec![unknown(line)],
        };
        let mut out = Vec::new();
        let mut recognised = false;
        let mut user_text = Vec::new();
        for b in &blocks {
            match b.get("type").and_then(Value::as_str) {
                Some("text") => {
                    recognised = true;
                    let text = b.get("text").and_then(Value::as_str).unwrap_or("");
                    if kind == "assistant" {
                        if !text.trim().is_empty() {
                            out.push(ChatBody::Assistant {
                                text: text.to_string(),
                            });
                        }
                    } else {
                        user_text.push(text);
                    }
                }
                Some("tool_use") => {
                    if let Some(body) = tool_use(b, m) {
                        recognised = true;
                        out.push(body);
                    }
                }
                Some("tool_result") => {
                    recognised = true;
                    out.extend(tool_result(b, m));
                }
                Some("thinking" | "redacted_thinking" | "image") => recognised = true,
                _ => {}
            }
        }
        let joined = user_text.join("\n");
        if !joined.trim().is_empty() {
            out.insert(
                0,
                ChatBody::User {
                    source: source_of(&joined, m.prefix.as_deref()),
                    text: joined,
                },
            );
        }
        if !recognised {
            return vec![unknown(line)];
        }
        out
    }

    /// Claude Code records a slash command as
    /// `<command-message>xherd:design</command-message>\n<command-name>/xherd:design</command-name>…`.
    fn source_of(text: &str, prefix: Option<&str>) -> Source {
        let Some(prefix) = prefix.filter(|p| !p.is_empty()) else {
            return Source::User;
        };
        let mut t = text.trim_start();
        if let Some(rest) = t.strip_prefix("<command-message>")
            && let Some((_, after)) = rest.split_once("</command-message>")
        {
            t = after.trim_start();
        }
        let named = t
            .strip_prefix("<command-name>")
            .is_some_and(|r| r.starts_with(prefix));
        if named || t.starts_with(prefix) {
            Source::Xherd
        } else {
            Source::User
        }
    }

    fn unknown(line: &str) -> ChatBody {
        ChatBody::Unknown {
            raw: head(line, UNKNOWN_MAX).to_string(),
        }
    }

    /// A `tool_use` block: a tool call, the plan, or a question.
    fn tool_use(b: &Value, m: &mut Mapper) -> Option<ChatBody> {
        let id = b.get("id").and_then(Value::as_str)?.to_string();
        let name = b.get("name").and_then(Value::as_str)?.to_string();
        let input = b.get("input").unwrap_or(&Value::Null);
        match name.as_str() {
            "TodoWrite" => Some(ChatBody::Plan {
                items: input
                    .get("todos")
                    .and_then(Value::as_array)
                    .map(|todos| todos.iter().map(plan_item).collect())
                    .unwrap_or_default(),
            }),
            QUESTION_TOOL => {
                let questions = questions_of(input);
                m.questions.insert(id.clone(), questions.clone());
                Some(ChatBody::Question {
                    id,
                    answerable: answerable(&questions),
                    questions,
                    state: Resolution::Waiting,
                })
            }
            _ => {
                let path = matches!(
                    name.as_str(),
                    "Edit" | "Write" | "MultiEdit" | "NotebookEdit"
                )
                .then(|| input.get("file_path").and_then(Value::as_str))
                .flatten()
                .map(str::to_string);
                let meta = ToolMeta {
                    summary: summary(&name, input),
                    name,
                    path,
                };
                m.tools.insert(id.clone(), meta.clone());
                Some(ChatBody::Tool {
                    id,
                    name: meta.name,
                    summary: meta.summary,
                    status: ToolStatus::Running,
                    result: None,
                    path: meta.path,
                })
            }
        }
    }

    /// A `tool_result` block: the finished tool, or the question's end. Nothing
    /// when the id is not in the log.
    fn tool_result(b: &Value, m: &Mapper) -> Option<ChatBody> {
        let id = b.get("tool_use_id").and_then(Value::as_str)?.to_string();
        if let Some(questions) = m.questions.get(&id) {
            return Some(ChatBody::Question {
                id,
                answerable: answerable(questions),
                questions: questions.clone(),
                state: Resolution::InTerminal,
            });
        }
        let meta = m.tools.get(&id)?;
        let failed = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
        let text = match b.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(blocks)) => blocks
                .iter()
                .filter_map(|x| x.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        Some(ChatBody::Tool {
            id,
            name: meta.name.clone(),
            summary: meta.summary.clone(),
            status: if failed {
                ToolStatus::Error
            } else {
                ToolStatus::Ok
            },
            result: (!text.is_empty()).then(|| head(&text, RESULT_MAX).to_string()),
            path: meta.path.clone(),
        })
    }

    fn plan_item(todo: &Value) -> PlanItem {
        let text = |k: &str| todo.get(k).and_then(Value::as_str).unwrap_or("");
        PlanItem {
            text: text("content").to_string(),
            status: match text("status") {
                "in_progress" => PlanStatus::InProgress,
                "completed" => PlanStatus::Completed,
                _ => PlanStatus::Pending,
            },
        }
    }

    fn questions_of(input: &Value) -> Vec<Question> {
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        input
            .get("questions")
            .and_then(Value::as_array)
            .map(|qs| {
                qs.iter()
                    .map(|q| Question {
                        question: text(q, "question"),
                        header: text(q, "header"),
                        multi_select: q
                            .get("multiSelect")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        options: q
                            .get("options")
                            .and_then(Value::as_array)
                            .map(|os| {
                                os.iter()
                                    .map(|o| QuestionOption {
                                        label: text(o, "label"),
                                        description: text(o, "description"),
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Keys reach options 1-9, and one of those is "Type something else".
    fn answerable(questions: &[Question]) -> bool {
        !questions.is_empty() && questions.iter().all(|q| (1..=8).contains(&q.options.len()))
    }
}

/// The `codex-jsonl` format: Codex's rollout file, one `{type, payload}`
/// record per line (R2). Messages and tool calls come from `response_item`
/// records only: the `event_msg` copies of the same messages are skipped, so
/// nothing is shown twice. Developer and system messages, context injected
/// as user messages, reasoning, world state, turn context and token records
/// are skipped. A `response_item` this mapper does not know is `Unknown`.
mod codex {
    use super::*;

    pub(super) fn map(line: &str, m: &mut Mapper) -> Vec<ChatBody> {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return vec![unknown(line)];
        };
        match v.get("type").and_then(Value::as_str) {
            Some("response_item") => match v.get("payload") {
                Some(p) => response_item(p, m).unwrap_or_else(|| vec![unknown(line)]),
                None => vec![unknown(line)],
            },
            Some("compacted") => vec![ChatBody::Notice {
                notice: NoticeKind::Compaction,
                text: "Conversation compacted".to_string(),
            }],
            Some(_) => Vec::new(),
            None => vec![unknown(line)],
        }
    }

    fn unknown(line: &str) -> ChatBody {
        ChatBody::Unknown {
            raw: head(line, UNKNOWN_MAX).to_string(),
        }
    }

    /// The bodies of a `response_item` payload; `None` when its shape is not
    /// known.
    fn response_item(p: &Value, m: &mut Mapper) -> Option<Vec<ChatBody>> {
        let text = |k: &str| p.get(k).and_then(Value::as_str);
        match text("type")? {
            "message" => Some(message(p, m)),
            "function_call" => {
                let args = text("arguments")
                    .and_then(|a| serde_json::from_str::<Value>(a).ok())
                    .unwrap_or(Value::Null);
                call(text("name")?, text("call_id")?, &args, m)
            }
            "custom_tool_call" => {
                let input = text("input").unwrap_or("");
                call(
                    text("name")?,
                    text("call_id")?,
                    &Value::String(input.to_string()),
                    m,
                )
            }
            "local_shell_call" => {
                let args = p.get("action").cloned().unwrap_or(Value::Null);
                call("shell", text("call_id")?, &args, m)
            }
            "function_call_output" | "custom_tool_call_output" => {
                Some(output(p, text("call_id")?, m))
            }
            "reasoning" | "additional_tools" => Some(Vec::new()),
            _ => None,
        }
    }

    fn message(p: &Value, m: &Mapper) -> Vec<ChatBody> {
        let role = p.get("role").and_then(Value::as_str).unwrap_or("");
        let text = p
            .get("content")
            .and_then(Value::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        if text.trim().is_empty() {
            return Vec::new();
        }
        match role {
            "assistant" => vec![ChatBody::Assistant { text }],
            "user" if !injected(&text) => {
                let xherd = m
                    .prefix
                    .as_deref()
                    .is_some_and(|p| !p.is_empty() && text.trim_start().starts_with(p));
                vec![ChatBody::User {
                    source: if xherd { Source::Xherd } else { Source::User },
                    text,
                }]
            }
            _ => Vec::new(),
        }
    }

    /// Context Codex adds as user messages (AGENTS.md, environment, skill
    /// lists): a tag-wrapped block or the AGENTS.md heading.
    fn injected(text: &str) -> bool {
        let t = text.trim_start();
        t.starts_with('<') || t.starts_with("# AGENTS.md instructions")
    }

    /// A tool call, or the plan.
    fn call(name: &str, id: &str, args: &Value, m: &mut Mapper) -> Option<Vec<ChatBody>> {
        if name == "update_plan" {
            let items = args
                .get("plan")
                .and_then(Value::as_array)
                .map(|plan| plan.iter().map(plan_item).collect())
                .unwrap_or_default();
            return Some(vec![ChatBody::Plan { items }]);
        }
        let (summary, path) = describe(name, args);
        let meta = ToolMeta {
            name: name.to_string(),
            summary,
            path,
        };
        m.tools.insert(id.to_string(), meta.clone());
        Some(vec![ChatBody::Tool {
            id: id.to_string(),
            name: meta.name,
            summary: meta.summary,
            status: ToolStatus::Running,
            result: None,
            path: meta.path,
        }])
    }

    /// The one-line summary of a call and the file it edits, when known.
    fn describe(name: &str, args: &Value) -> (String, Option<String>) {
        if name == "apply_patch" {
            let patch = args
                .as_str()
                .or_else(|| args.get("input").and_then(Value::as_str))
                .unwrap_or("");
            let path = patch.lines().find_map(|l| {
                ["*** Update File: ", "*** Add File: ", "*** Delete File: "]
                    .iter()
                    .find_map(|p| l.strip_prefix(p))
            });
            let summary = path.map_or("apply_patch".to_string(), |p| format!("Patch {p}"));
            return (cut(&summary, SUMMARY_MAX), path.map(str::to_string));
        }
        let command = match args.get("command").or_else(|| args.get("cmd")) {
            Some(Value::String(s)) => Some(s.clone()),
            // `["bash", "-lc", "cargo test"]` is shown as the script.
            Some(Value::Array(a)) => {
                let words: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                match words.as_slice() {
                    [_, flag, script] if flag.ends_with('c') => Some((*script).to_string()),
                    _ => Some(words.join(" ")),
                }
            }
            _ => None,
        };
        let summary = match command {
            Some(c) if !c.trim().is_empty() => {
                format!("Shell: {}", c.trim().lines().next().unwrap_or(""))
            }
            _ => name.to_string(),
        };
        (cut(&summary, SUMMARY_MAX), None)
    }

    /// A tool's output: the finished tool. Nothing when its call is not in
    /// the log.
    fn output(p: &Value, id: &str, m: &Mapper) -> Vec<ChatBody> {
        let Some(meta) = m.tools.get(id) else {
            return Vec::new();
        };
        let mut failed = false;
        let mut text = match p.get("output") {
            Some(Value::String(s)) => s.clone(),
            Some(o) => {
                failed = o.get("success").and_then(Value::as_bool) == Some(false);
                o.get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            }
            None => String::new(),
        };
        // Codex's shell tool answers `{"output": "...", "metadata": {"exit_code": 0}}`.
        if let Ok(inner) = serde_json::from_str::<Value>(&text)
            && let Some(out) = inner.get("output").and_then(Value::as_str)
        {
            failed |= inner
                .pointer("/metadata/exit_code")
                .and_then(Value::as_i64)
                .is_some_and(|c| c != 0);
            text = out.to_string();
        }
        vec![ChatBody::Tool {
            id: id.to_string(),
            name: meta.name.clone(),
            summary: meta.summary.clone(),
            status: if failed {
                ToolStatus::Error
            } else {
                ToolStatus::Ok
            },
            result: (!text.is_empty()).then(|| head(&text, RESULT_MAX).to_string()),
            path: meta.path.clone(),
        }]
    }

    fn plan_item(item: &Value) -> PlanItem {
        let text = |k: &str| item.get(k).and_then(Value::as_str).unwrap_or("");
        PlanItem {
            text: text("step").to_string(),
            status: match text("status") {
                "in_progress" => PlanStatus::InProgress,
                "completed" => PlanStatus::Completed,
                _ => PlanStatus::Pending,
            },
        }
    }
}

/// The ACP `session/update` format (R6): each line is the `update` object of
/// one notification. Message chunks are joined into one `Assistant` body,
/// flushed before the next update of another kind. The prompt itself is
/// logged by whoever sends it, so `user_message_chunk` (a `session/load`
/// replay) is skipped, as are thoughts and mode/command lists. An update
/// kind this mapper does not know is `Unknown`.
mod acp {
    use super::*;

    pub(super) fn map(line: &str, m: &mut Mapper) -> Vec<ChatBody> {
        let v = serde_json::from_str::<Value>(line).unwrap_or(Value::Null);
        match v.get("sessionUpdate").and_then(Value::as_str) {
            Some("agent_message_chunk") => {
                if let Some(t) = v.pointer("/content/text").and_then(Value::as_str) {
                    m.pending.push_str(t);
                }
                Vec::new()
            }
            Some(
                "agent_thought_chunk"
                | "user_message_chunk"
                | "available_commands_update"
                | "current_mode_update",
            ) => Vec::new(),
            Some("tool_call") => then(m, |m| {
                Some(tool_call(&v, m).unwrap_or_else(|| unknown(line)))
            }),
            Some("tool_call_update") => then(m, |m| tool_update(&v, m)),
            Some("plan") => then(m, |_| Some(ChatBody::Plan { items: plan(&v) })),
            _ => then(m, |_| Some(unknown(line))),
        }
    }

    /// The held message, then the body `f` gives, if any.
    fn then(m: &mut Mapper, f: impl FnOnce(&mut Mapper) -> Option<ChatBody>) -> Vec<ChatBody> {
        let mut out = m.flush();
        out.extend(f(m));
        out
    }

    fn unknown(line: &str) -> ChatBody {
        ChatBody::Unknown {
            raw: head(line, UNKNOWN_MAX).to_string(),
        }
    }

    fn status(v: &Value) -> ToolStatus {
        match v.get("status").and_then(Value::as_str) {
            Some("completed") => ToolStatus::Ok,
            Some("failed") => ToolStatus::Error,
            _ => ToolStatus::Running,
        }
    }

    fn summary_of(v: &Value) -> Option<String> {
        let title = v.get("title").and_then(Value::as_str)?.trim();
        (!title.is_empty()).then(|| cut(&title.replace('\n', " "), SUMMARY_MAX))
    }

    fn path_of(v: &Value) -> Option<String> {
        v.pointer("/locations/0/path")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The text of the content blocks, else the raw output.
    fn result_of(v: &Value) -> Option<String> {
        let text: Vec<&str> = v
            .get("content")
            .and_then(Value::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|b| b.pointer("/content/text").and_then(Value::as_str))
                    .collect()
            })
            .unwrap_or_default();
        let text = if text.is_empty() {
            match v.get("rawOutput") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => String::new(),
                Some(o) => o.to_string(),
            }
        } else {
            text.join("\n")
        };
        (!text.trim().is_empty()).then(|| head(&text, RESULT_MAX).to_string())
    }

    fn body(id: &str, meta: &ToolMeta, status: ToolStatus, result: Option<String>) -> ChatBody {
        ChatBody::Tool {
            id: id.to_string(),
            name: meta.name.clone(),
            summary: meta.summary.clone(),
            status,
            result,
            path: meta.path.clone(),
        }
    }

    fn tool_call(v: &Value, m: &mut Mapper) -> Option<ChatBody> {
        let id = v.get("toolCallId").and_then(Value::as_str)?;
        let name = v.get("kind").and_then(Value::as_str).unwrap_or("tool");
        let meta = ToolMeta {
            name: name.to_string(),
            summary: summary_of(v).unwrap_or_else(|| name.to_string()),
            path: path_of(v),
        };
        let out = body(id, &meta, status(v), result_of(v));
        m.tools.insert(id.to_string(), meta);
        Some(out)
    }

    /// The updated tool; nothing when its call is not in the log.
    fn tool_update(v: &Value, m: &mut Mapper) -> Option<ChatBody> {
        let id = v.get("toolCallId").and_then(Value::as_str)?;
        let meta = m.tools.get_mut(id)?;
        if let Some(s) = summary_of(v) {
            meta.summary = s;
        }
        if let Some(p) = path_of(v) {
            meta.path = Some(p);
        }
        Some(body(id, meta, status(v), result_of(v)))
    }

    fn plan(v: &Value) -> Vec<PlanItem> {
        v.get("entries")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .map(|e| PlanItem {
                        text: e
                            .get("content")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        status: match e.get("status").and_then(Value::as_str) {
                            Some("in_progress") => PlanStatus::InProgress,
                            Some("completed") => PlanStatus::Completed,
                            _ => PlanStatus::Pending,
                        },
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FIXTURE: &str = include_str!("../tests/fixtures/claude-transcript.jsonl");

    const QUESTION_SCREEN: &str = include_str!("../tests/fixtures/claude-question-screen.txt");

    #[test]
    fn a_question_is_found_on_the_screen() {
        let q = store_question();
        assert!(question_on_screen(QUESTION_SCREEN, &q));
        // Wrapped lines still match.
        let wrapped = QUESTION_SCREEN.replace("Which store", "Which\n   store");
        assert!(question_on_screen(&wrapped, &q));
    }

    #[test]
    fn a_question_is_not_on_another_screen() {
        let q = store_question();
        assert!(!question_on_screen("$ cargo test\n", &q));
        assert!(!question_on_screen(
            &QUESTION_SCREEN.replace("Memory", "Redis"),
            &q
        ));
        let empty = Question {
            question: " ".into(),
            ..q
        };
        assert!(!question_on_screen(QUESTION_SCREEN, &empty));
    }

    fn question(options: usize, multi_select: bool) -> Question {
        Question {
            multi_select,
            options: (0..options)
                .map(|i| QuestionOption {
                    label: format!("o{i}"),
                    description: String::new(),
                })
                .collect(),
            ..store_question()
        }
    }

    #[test]
    fn keys_of_each_page() {
        let single = question(2, false);
        assert_eq!(question_keys(&single, &[1], false), ["2"]);
        assert_eq!(question_keys(&single, &[0], true), ["1"]);
        let multi = question(3, true);
        assert_eq!(question_keys(&multi, &[0, 2], true), ["1", "3", "Right"]);
        assert_eq!(
            question_keys(&multi, &[2], false),
            ["3", "Down", "Down", "Down", "Down", "Enter"]
        );
    }

    #[test]
    fn picks_a_question_does_not_take_give_no_keys() {
        let single = question(2, false);
        assert!(question_keys(&single, &[], false).is_empty());
        assert!(question_keys(&single, &[0, 1], false).is_empty());
        assert!(question_keys(&single, &[2], false).is_empty());
        assert!(question_keys(&question(3, true), &[1, 1], false).is_empty());
        assert!(question_keys(&question(12, false), &[9], false).is_empty());
    }

    // The dialog's pages as Claude Code 2.1.358 draws them.
    const MULTI_PAGE: &str = "\
❯ Which targets should it build?
────────────────────────
  Ask  Store ✔   Targets   Submit

  Which targets should it build?
  ❯ 1. [ ] Linux
           Build for Linux.
    2. [ ] macOS
    3. [ ] Type something else
       Next

  ↑/↓ to navigate · ←/→ to switch · space to toggle · esc to cancel
";
    const SUBMIT_PAGE: &str = "\
────────────────────────
  Ask  Store ✔   Targets ✔   Submit

  Store:    SQLite
  Targets:  Linux

  ❯ 1. Submit answers
    2. Cancel
";

    fn targets() -> Question {
        let mut q = question(2, true);
        q.question = "Which targets should it build?".into();
        q.options[0].label = "Linux".into();
        q.options[1].label = "macOS".into();
        q
    }

    #[test]
    fn only_the_dialog_under_the_last_rule_counts() {
        let q = targets();
        assert!(question_on_screen(MULTI_PAGE, &q));
        // The same words in the scrollback, another page below.
        let scrollback = format!("{MULTI_PAGE}{SUBMIT_PAGE}");
        assert!(!question_on_screen(&scrollback, &q));
    }

    #[test]
    fn a_page_is_untouched_until_the_cursor_moves_or_a_box_is_ticked() {
        assert!(question_untouched(MULTI_PAGE));
        assert!(!question_untouched(
            &MULTI_PAGE.replace("[ ] Linux", "[✔] Linux")
        ));
        assert!(!question_untouched(
            &MULTI_PAGE.replace("❯ 1.", "  1.").replace("  2.", "❯ 2.")
        ));
    }

    #[test]
    fn the_submit_page_is_recognised() {
        assert!(question_submit_on_screen(SUBMIT_PAGE));
        assert!(!question_submit_on_screen(MULTI_PAGE));
        assert!(!question_submit_on_screen(
            &SUBMIT_PAGE.replace("❯ 1.", "  1.")
        ));
    }

    fn run(prefix: Option<&str>, text: &str) -> Vec<ChatBody> {
        let mut m = Mapper::new(prefix.map(str::to_string));
        text.lines().flat_map(|l| m.line(l)).collect()
    }

    #[test]
    fn the_fixture_gives_messages_and_skips_the_rest() {
        let bodies = run(Some("/xherd:"), FIXTURE);
        assert_eq!(
            bodies,
            vec![
                ChatBody::User {
                    text: "<command-message>xherd:commit</command-message>\n<command-name>/xherd:commit</command-name>\n<command-args>C05</command-args>".into(),
                    source: Source::Xherd,
                },
                ChatBody::Assistant {
                    text: "Starting T06: I'm reading the design.".into()
                },
                ChatBody::User {
                    text: "Please also check the docs".into(),
                    source: Source::User,
                },
                ChatBody::Assistant {
                    text: "Done.".into()
                },
                tool("toolu_1", "Bash", "Bash: cargo test", ToolStatus::Running, None, None),
                tool(
                    "toolu_1",
                    "Bash",
                    "Bash: cargo test",
                    ToolStatus::Ok,
                    Some("test result: ok. 3 passed"),
                    None
                ),
                tool("toolu_2", "Bash", "Bash: cargo clippy", ToolStatus::Running, None, None),
                tool(
                    "toolu_2",
                    "Bash",
                    "Bash: cargo clippy",
                    ToolStatus::Error,
                    Some("error: boom"),
                    None
                ),
                tool("toolu_3", "Edit", "Edit src/a.rs", ToolStatus::Running, None, Some("src/a.rs")),
                tool(
                    "toolu_3",
                    "Edit",
                    "Edit src/a.rs",
                    ToolStatus::Ok,
                    Some("The file src/a.rs has been updated."),
                    Some("src/a.rs")
                ),
                ChatBody::Plan {
                    items: vec![
                        PlanItem {
                            text: "Write the mapper".into(),
                            status: PlanStatus::InProgress
                        },
                        PlanItem {
                            text: "Test it".into(),
                            status: PlanStatus::Pending
                        },
                        PlanItem {
                            text: "Read the design".into(),
                            status: PlanStatus::Completed
                        },
                    ]
                },
                ChatBody::Question {
                    id: "toolu_5".into(),
                    questions: vec![store_question()],
                    answerable: true,
                    state: Resolution::Waiting,
                },
                ChatBody::Question {
                    id: "toolu_5".into(),
                    questions: vec![store_question()],
                    answerable: true,
                    state: Resolution::InTerminal,
                },
                ChatBody::Notice {
                    notice: NoticeKind::Compaction,
                    text: "Conversation compacted".into()
                },
            ]
        );
    }

    fn tool(
        id: &str,
        name: &str,
        summary: &str,
        status: ToolStatus,
        result: Option<&str>,
        path: Option<&str>,
    ) -> ChatBody {
        ChatBody::Tool {
            id: id.into(),
            name: name.into(),
            summary: summary.into(),
            status,
            result: result.map(str::to_string),
            path: path.map(str::to_string),
        }
    }

    fn store_question() -> Question {
        Question {
            question: "Which store should the cache use?".into(),
            header: "Store".into(),
            multi_select: false,
            options: vec![
                QuestionOption {
                    label: "SQLite".into(),
                    description: "One file, already a dependency".into(),
                },
                QuestionOption {
                    label: "Memory".into(),
                    description: "Lost at restart".into(),
                },
            ],
        }
    }

    #[test]
    fn results_of_unknown_tools_are_dropped_and_forgotten_ids_too() {
        let call = json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"x"}}]}})
        .to_string();
        let result = |text: String| {
            json!({"type":"user","message":{"content":[
                {"type":"tool_result","tool_use_id":"t1","content":text}]}})
            .to_string()
        };
        let mut m = Mapper::default();
        assert_eq!(m.line(&call).len(), 1);
        let ChatBody::Tool {
            result: Some(r), ..
        } = &m.line(&result("é".repeat(RESULT_MAX)))[0]
        else {
            panic!("tool expected");
        };
        assert!(r.len() <= RESULT_MAX);
        m.forget(["t1"]);
        assert_eq!(m.line(&result("late".into())), vec![]);
    }

    #[test]
    fn questions_with_up_to_eight_options_are_answerable() {
        let ask = |qs: Value| {
            json!({"type":"assistant","message":{"content":[
                {"type":"tool_use","id":"q","name":QUESTION_TOOL,"input":{"questions":qs}}]}})
            .to_string()
        };
        let one = json!({"question":"a?","options":[{"label":"x"}]});
        let multi = json!({"question":"b?","multiSelect":true,"options":[{"label":"x"}]});
        let answerable = |qs: Value| {
            let mut m = Mapper::default();
            let ChatBody::Question { answerable, .. } = m.line(&ask(qs)).remove(0) else {
                panic!("question expected");
            };
            answerable
        };
        assert!(answerable(json!([one.clone()])));
        assert!(answerable(json!([multi.clone()])));
        assert!(answerable(json!([one, multi])));
        let nine = json!({"question":"c?","options":vec![json!({"label":"x"}); 9]});
        assert!(!answerable(json!([nine])));
        assert!(!answerable(json!([{"question":"d?","options":[]}])));
        assert!(!answerable(json!([])));
    }

    #[test]
    fn a_tool_use_without_an_id_is_unknown() {
        let mut m = Mapper::default();
        let line =
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash"}]}})
                .to_string();
        assert!(matches!(m.line(&line)[..], [ChatBody::Unknown { .. }]));
    }

    #[test]
    fn a_message_that_is_not_a_command_is_the_users() {
        let line =
            json!({"type":"user","message":{"role":"user","content":"/commit now"}}).to_string();
        let mut m = Mapper::new(Some("/xherd:".into()));
        assert!(matches!(
            m.line(&line)[0],
            ChatBody::User {
                source: Source::User,
                ..
            }
        ));
        let mut none = Mapper::default();
        let cmd =
            json!({"type":"user","message":{"role":"user","content":"/xherd:next"}}).to_string();
        assert!(matches!(
            none.line(&cmd)[0],
            ChatBody::User {
                source: Source::User,
                ..
            }
        ));
        assert!(matches!(
            m.line(&cmd)[0],
            ChatBody::User {
                source: Source::Xherd,
                ..
            }
        ));
    }

    #[test]
    fn sidechain_meta_and_other_types_are_skipped() {
        let mut m = Mapper::default();
        for line in [
            json!({"type":"file-history-snapshot","snapshot":{}}),
            json!({"type":"summary","summary":"x"}),
            json!({"type":"user","isMeta":true,"message":{"content":"hidden"}}),
            json!({"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"sub"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":""}]}}),
            json!({"type":"system","subtype":"turn_duration"}),
        ] {
            assert_eq!(m.line(&line.to_string()), vec![], "{line}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_unknown_and_never_panics() {
        let mut m = Mapper::default();
        assert!(matches!(m.line("not json {"), v if matches!(v[..], [ChatBody::Unknown { .. }])));
        let no_content = json!({"type":"user","message":{"role":"user"}}).to_string();
        assert!(matches!(
            m.line(&no_content)[..],
            [ChatBody::Unknown { .. }]
        ));
        let odd =
            json!({"type":"assistant","message":{"content":[{"type":"hologram"}]}}).to_string();
        assert!(matches!(m.line(&odd)[..], [ChatBody::Unknown { .. }]));
        let long = format!("é{}", "é".repeat(UNKNOWN_MAX));
        let ChatBody::Unknown { raw } = &m.line(&long)[0] else {
            panic!("unknown expected");
        };
        assert!(raw.len() <= UNKNOWN_MAX);
    }

    #[test]
    fn summaries_are_one_short_line() {
        assert_eq!(
            summary("Edit", &json!({"file_path":"src/a.rs"})),
            "Edit src/a.rs"
        );
        assert_eq!(summary("Read", &json!({"file_path":"x"})), "Read x");
        assert_eq!(
            summary("Bash", &json!({"command":"cargo test\nsecond line"})),
            "Bash: cargo test"
        );
        assert_eq!(summary("Grep", &json!({"pattern":"pat"})), "Grep \"pat\"");
        assert_eq!(summary("WebSearch", &json!({"query":"q"})), "WebSearch");
        assert_eq!(summary("Edit", &json!({})), "Edit");
        let long = summary("Bash", &json!({"command":"x".repeat(500)}));
        assert_eq!(long.chars().count(), SUMMARY_MAX);
        assert!(long.ends_with('…'));
    }

    const CODEX: &str = include_str!("../tests/fixtures/codex-rollout.jsonl");

    fn codex_run(prefix: Option<&str>) -> Vec<ChatBody> {
        let mut m = Mapper::with_format(prefix.map(str::to_string), Format::Codex);
        CODEX.lines().flat_map(|l| m.line(l)).collect()
    }

    #[test]
    fn the_codex_rollout_gives_messages_tools_and_plan() {
        let bodies = codex_run(Some("$xherd-"));
        let unknown = bodies
            .iter()
            .filter(|b| matches!(b, ChatBody::Unknown { .. }))
            .count();
        assert_eq!(unknown, 2, "the hologram record and the unreadable line");
        let shown: Vec<ChatBody> = bodies
            .into_iter()
            .filter(|b| !matches!(b, ChatBody::Unknown { .. }))
            .collect();
        assert_eq!(
            shown,
            vec![
                ChatBody::User {
                    text: "$xherd-next".into(),
                    source: Source::Xherd,
                },
                ChatBody::Assistant {
                    text: "Starting T01.".into()
                },
                tool(
                    "call_1",
                    "shell",
                    "Shell: cargo test",
                    ToolStatus::Running,
                    None,
                    None
                ),
                tool(
                    "call_1",
                    "shell",
                    "Shell: cargo test",
                    ToolStatus::Ok,
                    Some("test result: ok. 3 passed"),
                    None
                ),
                tool(
                    "call_2",
                    "shell",
                    "Shell: cargo clippy",
                    ToolStatus::Running,
                    None,
                    None
                ),
                tool(
                    "call_2",
                    "shell",
                    "Shell: cargo clippy",
                    ToolStatus::Error,
                    Some("error: boom"),
                    None
                ),
                tool(
                    "call_3",
                    "apply_patch",
                    "Patch src/a.rs",
                    ToolStatus::Running,
                    None,
                    Some("src/a.rs")
                ),
                tool(
                    "call_3",
                    "apply_patch",
                    "Patch src/a.rs",
                    ToolStatus::Ok,
                    Some("Success. Updated the following files:\nM src/a.rs"),
                    Some("src/a.rs")
                ),
                ChatBody::Plan {
                    items: vec![
                        PlanItem {
                            text: "Write the mapper".into(),
                            status: PlanStatus::InProgress
                        },
                        PlanItem {
                            text: "Test it".into(),
                            status: PlanStatus::Pending
                        },
                        PlanItem {
                            text: "Read the design".into(),
                            status: PlanStatus::Completed
                        },
                    ]
                },
                ChatBody::Assistant {
                    text: "Done.".into()
                },
                ChatBody::Notice {
                    notice: NoticeKind::Compaction,
                    text: "Conversation compacted".into()
                },
            ]
        );
    }

    #[test]
    fn a_codex_message_is_the_users_without_the_prefix() {
        let bodies = codex_run(None);
        assert!(matches!(
            bodies[0],
            ChatBody::User {
                source: Source::User,
                ..
            }
        ));
    }

    #[test]
    fn codex_records_that_are_not_chat_are_skipped() {
        let mut m = Mapper::with_format(None, Format::Codex);
        for line in [
            json!({"type":"session_meta","payload":{}}),
            json!({"type":"event_msg","payload":{"type":"turn_aborted"}}),
            json!({"type":"turn_context","payload":{}}),
            json!({"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"rules"}]}}),
            json!({"type":"response_item","payload":{"type":"reasoning"}}),
        ] {
            assert_eq!(m.line(&line.to_string()), vec![], "{line}");
        }
        let no_type = json!({"payload":{}}).to_string();
        assert!(matches!(m.line(&no_type)[..], [ChatBody::Unknown { .. }]));
        let no_id =
            json!({"type":"response_item","payload":{"type":"function_call","name":"shell"}})
                .to_string();
        assert!(matches!(m.line(&no_id)[..], [ChatBody::Unknown { .. }]));
    }

    const ACP: &str = include_str!("../tests/fixtures/acp-updates.jsonl");

    #[test]
    fn acp_updates_give_one_message_tools_and_plan() {
        let mut m = Mapper::with_format(None, Format::Acp);
        let mut bodies: Vec<ChatBody> = ACP.lines().flat_map(|l| m.line(l)).collect();
        bodies.extend(m.flush());
        let unknown = bodies
            .iter()
            .filter(|b| matches!(b, ChatBody::Unknown { .. }))
            .count();
        assert_eq!(unknown, 2, "the unknown kind and the unreadable line");
        let shown: Vec<ChatBody> = bodies
            .into_iter()
            .filter(|b| !matches!(b, ChatBody::Unknown { .. }))
            .collect();
        assert_eq!(
            shown,
            vec![
                ChatBody::Assistant {
                    text: "Starting T01.".into()
                },
                tool(
                    "t1",
                    "execute",
                    "cargo test",
                    ToolStatus::Running,
                    None,
                    None
                ),
                tool(
                    "t1",
                    "execute",
                    "cargo test",
                    ToolStatus::Ok,
                    Some("test result: ok. 3 passed"),
                    None
                ),
                tool(
                    "t2",
                    "edit",
                    "Edit src/a.rs",
                    ToolStatus::Running,
                    None,
                    Some("src/a.rs")
                ),
                tool(
                    "t2",
                    "edit",
                    "Edit src/a.rs",
                    ToolStatus::Error,
                    Some("no such file"),
                    Some("src/a.rs")
                ),
                ChatBody::Plan {
                    items: vec![
                        PlanItem {
                            text: "Write the mapper".into(),
                            status: PlanStatus::InProgress
                        },
                        PlanItem {
                            text: "Test it".into(),
                            status: PlanStatus::Pending
                        },
                        PlanItem {
                            text: "Read the design".into(),
                            status: PlanStatus::Completed
                        },
                    ]
                },
                ChatBody::Assistant {
                    text: "Done.".into()
                },
            ]
        );
    }

    #[test]
    fn acp_flush_ends_a_message_once() {
        let mut m = Mapper::with_format(None, Format::Acp);
        let chunk = |t: &str| {
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":t}})
                .to_string()
        };
        assert_eq!(m.line(&chunk("Hel")), vec![]);
        assert_eq!(m.line(&chunk("lo")), vec![]);
        assert_eq!(
            m.flush(),
            vec![ChatBody::Assistant {
                text: "Hello".into()
            }]
        );
        assert_eq!(m.flush(), vec![]);
        let mut claude = Mapper::new(None);
        assert_eq!(claude.flush(), vec![]);
    }

    #[test]
    fn events_serialize_flat_and_camel_case() {
        let e = ChatEvent {
            seq: 1,
            at: 5,
            session: None,
            end: Some(9),
            agent: None,
            body: ChatBody::Permission {
                id: "p1".into(),
                tool: "Bash".into(),
                summary: "Bash: ls".into(),
                options: vec![PermOption::Allow, PermOption::AllowAlways],
                state: Resolution::Answered {
                    answer: "allow".into(),
                    from: AnsweredFrom::Chat,
                },
            },
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(
            v,
            json!({"seq":1,"at":5,"end":9,"kind":"permission","id":"p1","tool":"Bash",
                "summary":"Bash: ls","options":["allow","allow-always"],
                "state":{"state":"answered","answer":"allow","from":"chat"}})
        );
        assert_eq!(serde_json::from_value::<ChatEvent>(v).unwrap(), e);
    }

    #[test]
    fn the_needs_terminal_notice_is_kebab_case() {
        let e = ChatEvent {
            seq: 2,
            at: 6,
            session: None,
            end: None,
            agent: None,
            body: ChatBody::Notice {
                notice: NoticeKind::NeedsTerminal,
                text: "Open the terminal to answer".into(),
            },
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["kind"], "notice");
        assert_eq!(v["notice"], "needs-terminal");
        assert_eq!(serde_json::from_value::<ChatEvent>(v).unwrap(), e);
    }
}
