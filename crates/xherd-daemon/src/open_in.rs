//! Open in… (spec §12.6, design §8.7): editor URLs that work because the
//! workspace has the same path on the host (R-701), the Dev Containers
//! entry (R-702), the user's own links (R-706) and the `xherd-term://` link
//! a handler on the user's computer opens in a terminal (R-707). Every entry
//! is a link the browser opens; nothing on the host listens for the daemon.

use serde::{Deserialize, Serialize};
use xherd_core::config::{OpenIn, OpenLink};
use xherd_core::paths::write_atomic;

use crate::{ActionError, Daemon, UserAction};

/// Version of the link handler and its installer; bumped whenever either
/// script changes, so the UI offers an update.
pub const HANDLER_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub id: String,
    pub label: String,
    /// `url` (a link the browser opens) or `run` (the UI posts to the daemon,
    /// which opens the folder on this computer).
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// What the installed handler reported (`<data>/terminal-handler.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandlerRecord {
    pub version: u32,
    /// The xherd build that rendered the installer.
    pub xherd: String,
    /// `mac` or `linux`.
    pub os: String,
    /// Installed terminals, the desktop's default first.
    pub terminals: Vec<String>,
    /// The worktrees root the handler accepts.
    pub root: String,
    pub at: i64,
}

/// What the installer reports (`POST /open-in/terminal-handler`): a record,
/// or `{"installed": false}` after an uninstall.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum HandlerReport {
    Removed {
        installed: bool,
    },
    Installed {
        version: u32,
        xherd: String,
        os: String,
        terminals: Vec<String>,
        root: String,
    },
}

impl HandlerReport {
    /// Checks the report and turns it into the record to keep (`None`:
    /// remove it). `at` is now.
    pub fn into_record(self, at: i64) -> Result<Option<HandlerRecord>, String> {
        match self {
            HandlerReport::Removed { installed: false } => Ok(None),
            HandlerReport::Removed { installed: true } => {
                Err("an installed handler reports its version".into())
            }
            HandlerReport::Installed {
                version,
                xherd,
                os,
                terminals,
                root,
            } => {
                let plain = |what: &str, v: &str| {
                    if v.is_empty() || v.len() > 4096 || v.chars().any(char::is_control) {
                        Err(format!("bad {what}"))
                    } else {
                        Ok(())
                    }
                };
                if version < 1 {
                    return Err("bad version".into());
                }
                plain("xherd", &xherd)?;
                plain("root", &root)?;
                if os != "mac" && os != "linux" {
                    return Err("os must be mac or linux".into());
                }
                if terminals.len() > 16
                    || terminals
                        .iter()
                        .any(|t| !xherd_core::config::TERMINAL_APPS.contains(&t.as_str()))
                {
                    return Err("unknown terminal".into());
                }
                Ok(Some(HandlerRecord {
                    version,
                    xherd,
                    os,
                    terminals,
                    root,
                    at,
                }))
            }
        }
    }
}

/// The link handler (`xherd-open-terminal`), shipped inside the installer.
pub const HANDLER_SH: &str = include_str!("terminal-handler.sh");
/// The installer template that `handler_script` renders.
pub const INSTALL_SH: &str = include_str!("terminal-install.sh");

/// The installer for this computer: `root` (the worktrees folder the handler
/// accepts) and `report_url` (where it reports, `http://host:port`) are baked
/// into single-quoted shell literals, the AppleScript and the report's JSON,
/// so a value with a quote, `\`, `$`, a backquote or a control character is
/// refused.
pub fn handler_script(root: &str, report_url: &str) -> Result<String, String> {
    let plain = |what: &str, v: &str| {
        if v.is_empty()
            || v.chars()
                .any(|c| c.is_control() || matches!(c, '\'' | '"' | '\\' | '$' | '`'))
        {
            Err(format!(
                "the {what} has a character the handler cannot carry"
            ))
        } else {
            Ok(())
        }
    };
    plain("worktrees folder", root)?;
    if !root.starts_with('/') {
        return Err("the worktrees folder is not an absolute path".into());
    }
    plain("report address", report_url)?;
    if !(report_url.starts_with("http://") || report_url.starts_with("https://"))
        || report_url.contains(char::is_whitespace)
    {
        return Err("the report address is not an http address".into());
    }
    plain("xherd version", xherd_core::BUILD_VERSION)?;
    let root = root.trim_end_matches('/');
    let root = if root.is_empty() { "/" } else { root };
    // Values first, then the handler, so nothing in it is ever replaced.
    let script = INSTALL_SH
        .replace("@ROOT@", root)
        .replace("@REPORT_URL@", report_url.trim_end_matches('/'))
        .replace("@VERSION@", &HANDLER_VERSION.to_string())
        .replace("@XHERD@", xherd_core::BUILD_VERSION);
    let handler = format!("{}\n", HANDLER_SH.trim_end_matches('\n'));
    Ok(script.replacen("@HANDLER@\n", &handler, 1))
}

/// Percent-encodes every byte but the unreserved ones; `keep_slash` keeps `/`.
fn pct(s: &str, keep_slash: bool) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            b'/' if keep_slash => "/".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A path for a URL: each segment encoded, `/` kept.
pub fn pct_path(s: &str) -> String {
    pct(s, true)
}

/// A query value or a single segment: `/` encoded too.
pub fn pct_all(s: &str) -> String {
    pct(s, false)
}

/// The label of the file-manager entry for an OS (`std::env::consts::OS`).
pub fn files_label(os: &str) -> &'static str {
    match os {
        "macos" => "Finder",
        "windows" => "File Explorer",
        _ => "Files",
    }
}

/// The command that shows `dir` in the OS file manager: `open`, `explorer`
/// or `xdg-open`. Argv only, never a shell.
pub fn opener_argv(os: &str, dir: &str) -> Vec<String> {
    let program = match os {
        "macos" => "open",
        "windows" => "explorer",
        _ => "xdg-open",
    };
    vec![program.into(), dir.into()]
}

/// The label of the entry that shows one file in the file manager.
pub fn reveal_label(os: &str) -> String {
    format!("Show in {}", files_label(os))
}

/// The command that shows `file` selected in the OS file manager; `xdg-open`
/// cannot select, so it gets the folder that holds the file. Never opens the
/// file itself (R-709).
pub fn reveal_argv(os: &str, file: &std::path::Path) -> Vec<String> {
    let text = |p: &std::path::Path| p.to_string_lossy().into_owned();
    match os {
        "macos" => vec!["open".into(), "-R".into(), text(file)],
        "windows" => vec!["explorer".into(), "/select,".into(), text(file)],
        _ => opener_argv(os, &text(file.parent().unwrap_or(file))),
    }
}

/// Whether the opener's exit code means it worked: `explorer` exits 1 even
/// when it opened the folder.
pub fn opener_succeeded(os: &str, code: Option<i32>) -> bool {
    match code {
        Some(0) => true,
        Some(1) => os == "windows",
        _ => false,
    }
}

fn link(id: &str, label: &str, u: String) -> Target {
    Target {
        id: id.into(),
        label: label.into(),
        kind: "url",
        url: Some(u),
    }
}

/// URL-scheme entries for a folder (R-701), and Dev Containers in the
/// container (R-702, `container`: its id, the hostname).
pub fn url_targets(dir: &str, container: Option<&str>) -> Vec<Target> {
    let enc = pct_path(dir);
    let mut out = vec![
        link("vscode", "VS Code", format!("vscode://file{enc}")),
        link("cursor", "Cursor", format!("cursor://file{enc}")),
        link("zed", "Zed", format!("zed://file{enc}")),
    ];
    if let Some(c) = container.filter(|c| !c.is_empty()) {
        out.push(link(
            "devcontainer",
            "VS Code, inside the xherd container",
            format!(
                "vscode://vscode-remote/attached-container+{}{enc}",
                hex::encode(c)
            ),
        ));
    }
    out
}

/// The `xherd-term://` link (R-707), with the chosen terminal when one is set.
pub fn terminal_link(dir: &str, terminal: Option<&str>) -> Target {
    let mut u = format!("xherd-term://open?dir={}", pct_path(dir));
    if let Some(t) = terminal.filter(|t| !t.is_empty()) {
        u.push_str("&terminal=");
        u.push_str(&pct_all(t));
    }
    link("terminal", "Terminal", u)
}

/// The user's links (R-706), `{dir}`, `{agent}` and `{file}` replaced,
/// encoded. With a `file`, only the links that contain `{file}`; without one,
/// only the others.
pub fn user_links(dir: &str, agent: &str, file: Option<&str>, links: &[OpenLink]) -> Vec<Target> {
    let (dir, agent) = (pct_path(dir), pct_all(agent));
    let file = file.map(pct_path);
    links
        .iter()
        .filter(|l| l.url.contains("{file}") == file.is_some())
        .map(|l| {
            let mut u = l.url.replace("{dir}", &dir).replace("{agent}", &agent);
            if let Some(f) = &file {
                u = u.replace("{file}", f);
            }
            link(&format!("link:{}", l.id), &l.label, u)
        })
        .collect()
}

/// The file-manager entry: the UI posts to `open-files` instead of following
/// a link.
pub fn files_target() -> Target {
    Target {
        id: "files".into(),
        label: files_label(std::env::consts::OS).into(),
        kind: "run",
        url: None,
    }
}

/// Every entry for an agent's worktree: editors, the file manager (`files`:
/// a local request on a native install), the terminal (only once a handler
/// reported, R-707), the user's links, minus the hidden ids.
pub fn agent_targets(
    dir: &str,
    agent: &str,
    container: Option<&str>,
    cfg: &OpenIn,
    handler: bool,
    files: bool,
) -> Vec<Target> {
    let mut out = url_targets(dir, container);
    if files {
        out.push(files_target());
    }
    if handler {
        out.push(terminal_link(dir, cfg.terminal.as_deref()));
    }
    out.extend(user_links(dir, agent, None, &cfg.links));
    out.retain(|t| !cfg.hidden.contains(&t.id));
    out
}

/// Every entry for one file of a worktree (R-709): editors, the reveal entry
/// (`files`, as in `agent_targets`) and the user's `{file}` links, minus the
/// hidden ids. No terminal and no Dev Containers.
pub fn file_targets(file: &str, dir: &str, agent: &str, cfg: &OpenIn, files: bool) -> Vec<Target> {
    let mut out = url_targets(file, None);
    if files {
        out.push(Target {
            label: reveal_label(std::env::consts::OS),
            ..files_target()
        });
    }
    out.extend(user_links(dir, agent, Some(file), &cfg.links));
    out.retain(|t| !cfg.hidden.contains(&t.id));
    out
}

impl Daemon {
    /// `GET /jobs/:id/open-targets`: what works for this agent from a
    /// local browser (R-671), minus what Settings hides (R-706). `local`: the
    /// request came from this computer; only then (and not in the container)
    /// is the file manager listed. With `path`, the entries for that file of
    /// the worktree (R-709).
    pub async fn open_targets(
        &self,
        who: &str,
        local: bool,
        path: Option<&str>,
    ) -> Result<Vec<Target>, ActionError> {
        let a = self.action(who, UserAction::Get).await?;
        let wd = crate::workdir_of(&a)?;
        let dir = wd.to_string_lossy().into_owned();
        let open_in = self.live_config().open_in.clone();
        let files = local && !self.sandbox;
        if let Some(p) = path {
            crate::worktree_file(wd, p)?;
            // Not the canonical path: links match the host as the worktree's
            // do (R-701).
            let file = wd.join(p).to_string_lossy().into_owned();
            return Ok(file_targets(&file, &dir, &a.name, &open_in, files));
        }
        Ok(agent_targets(
            &dir,
            &a.name,
            self.container().as_deref(),
            &open_in,
            self.handler_record().is_some(),
            files,
        ))
    }

    /// `POST /jobs/:id/open-files` (native only): shows the job's worktree, or
    /// with `path` one of its files (R-709), in the OS file manager. The caller
    /// has checked that the request is local; `openIn.hidden` does not matter,
    /// it only hides the menu entry.
    pub async fn open_files(&self, who: &str, path: Option<&str>) -> Result<(), ActionError> {
        if self.sandbox {
            return Err(ActionError {
                code: "native_only",
                message: "xherd runs in a container: open the folder from your computer".into(),
            });
        }
        let a = self.action(who, UserAction::Get).await?;
        let wd = crate::workdir_of(&a)?;
        let os = std::env::consts::OS;
        let mut argv = match path {
            Some(p) => reveal_argv(os, &crate::worktree_file(wd, p)?),
            None => opener_argv(os, &wd.to_string_lossy()),
        };
        if let Some(prefix) = &self.file_opener {
            argv.splice(..1, prefix.iter().cloned());
        }
        // The file manager may keep the opener's output: it must not be killed.
        let mut cmd = xherd_core::exec::Cmd::new(argv)
            .timeout(std::time::Duration::from_secs(10))
            .leave_background();
        // Not in the allowlist, but the desktop's opener reads them.
        for k in [
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "XDG_CURRENT_DESKTOP",
            "DBUS_SESSION_BUS_ADDRESS",
            "DISPLAY",
            "WAYLAND_DISPLAY",
        ] {
            if let Ok(v) = std::env::var(k) {
                cmd = cmd.env(k, v);
            }
        }
        let out = xherd_core::exec::run(cmd).await.map_err(|e| ActionError {
            code: "io",
            message: format!("could not run the file manager: {e}"),
        })?;
        if !out.timed_out && opener_succeeded(os, out.code) {
            return Ok(());
        }
        let lines: Vec<&str> = out.stderr.lines().collect();
        let tail = lines[lines.len().saturating_sub(20)..].join("\n");
        let why = if out.timed_out {
            "timed out".to_string()
        } else {
            match out.code {
                Some(c) => format!("exit {c}"),
                None => "killed".into(),
            }
        };
        Err(ActionError {
            code: "open_failed",
            message: format!("the file manager failed ({why}): {tail}"),
        })
    }

    /// The container id (its hostname), in the container only (R-702).
    fn container(&self) -> Option<String> {
        self.sandbox
            .then(|| std::fs::read_to_string("/etc/hostname").ok())
            .flatten()
            .map(|h| h.trim().to_string())
    }

    /// The installed handler's last report, if any (a file that does not
    /// parse counts as none).
    pub fn handler_record(&self) -> Option<HandlerRecord> {
        let bytes = std::fs::read(self.paths.terminal_handler()).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Stores the handler's report, or removes it (`None`: uninstalled).
    pub fn record_handler(&self, rec: Option<&HandlerRecord>) -> std::io::Result<()> {
        let path = self.paths.terminal_handler();
        match rec {
            Some(r) => write_atomic(
                &path,
                &serde_json::to_vec_pretty(r).map_err(std::io::Error::other)?,
                Some(0o600),
            ),
            None => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        }
    }

    /// The worktrees root the handler must accept, from the live config.
    pub fn worktrees_root(&self) -> String {
        self.live_config()
            .workspace_root()
            .join("worktrees")
            .to_string_lossy()
            .into_owned()
    }

    /// `POST /open-in/terminal-handler/install` (native only): runs the
    /// installer as the user the daemon runs as, reporting to this daemon on
    /// loopback. Returns whether it succeeded and the end of its output.
    pub async fn install_terminal_handler(
        &self,
        uninstall: bool,
    ) -> Result<(bool, String), ActionError> {
        if self.sandbox {
            return Err(ActionError {
                code: "native_only",
                message: "xherd runs in a container: run the command from Settings → Open in \
                          on your computer"
                    .into(),
            });
        }
        let report = format!("http://127.0.0.1:{}", self.config.port);
        let script = handler_script(&self.worktrees_root(), &report).map_err(|m| ActionError {
            code: "bad_config",
            message: m,
        })?;
        let op = if uninstall { "uninstall" } else { "install" };
        let mut cmd = xherd_core::exec::Cmd::new(["sh", "-s", op])
            .stdin(script)
            .timeout(std::time::Duration::from_secs(60));
        // Not in the allowlist, but xdg-mime and terminal detection read them.
        for k in [
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "TERMINAL",
            "XDG_CURRENT_DESKTOP",
            "DBUS_SESSION_BUS_ADDRESS",
            "DISPLAY",
            "WAYLAND_DISPLAY",
        ] {
            if let Ok(v) = std::env::var(k) {
                cmd = cmd.env(k, v);
            }
        }
        let out = xherd_core::exec::run(cmd).await.map_err(|e| ActionError {
            code: "io",
            message: format!("could not run the installer: {e}"),
        })?;
        let text = format!("{}{}", out.stdout_str(), out.stderr);
        let lines: Vec<&str> = text.lines().collect();
        let tail = lines[lines.len().saturating_sub(20)..].join("\n");
        Ok((out.success(), tail))
    }

    /// `GET /open-in`, for Settings → Open in: the link entries this daemon
    /// offers and the handler's state.
    pub fn open_in_view(&self) -> serde_json::Value {
        let links: Vec<_> = url_targets("/", self.container().as_deref())
            .into_iter()
            .map(|t| serde_json::json!({"id": t.id, "label": t.label}))
            .collect();
        let rec = self.handler_record();
        let update = rec.as_ref().is_some_and(|r| r.version < HANDLER_VERSION);
        let moved = rec
            .as_ref()
            .is_some_and(|r| r.root != self.worktrees_root());
        serde_json::json!({
            "links": links,
            "filesLabel": files_label(std::env::consts::OS),
            "native": !self.sandbox,
            "handler": {
                "shipped": HANDLER_VERSION,
                "installed": rec,
                "updateAvailable": update,
                "rootChanged": moved,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_entry_is_named_after_the_os() {
        assert_eq!(files_label("macos"), "Finder");
        assert_eq!(files_label("windows"), "File Explorer");
        assert_eq!(files_label("linux"), "Files");
        assert_eq!(files_label("freebsd"), "Files");
    }

    #[test]
    fn the_opener_gets_the_folder_as_one_argument() {
        assert_eq!(opener_argv("macos", "/w/a"), ["open", "/w/a"]);
        assert_eq!(opener_argv("linux", "/w/a"), ["xdg-open", "/w/a"]);
        assert_eq!(opener_argv("windows", r"C:\w\a"), ["explorer", r"C:\w\a"]);
        let dir = "/Users/me/x herd/wt/é; rm -rf";
        assert_eq!(opener_argv("macos", dir), ["open", dir]);
    }

    #[test]
    fn a_file_is_revealed_never_opened() {
        let f = std::path::Path::new("/w/a/x y/é;.sh");
        assert_eq!(reveal_argv("macos", f), ["open", "-R", "/w/a/x y/é;.sh"]);
        assert_eq!(
            reveal_argv("windows", f),
            ["explorer", "/select,", "/w/a/x y/é;.sh"]
        );
        assert_eq!(reveal_argv("linux", f), ["xdg-open", "/w/a/x y"]);
        assert_eq!(reveal_label("macos"), "Show in Finder");
        assert_eq!(reveal_label("windows"), "Show in File Explorer");
        assert_eq!(reveal_label("linux"), "Show in Files");
    }

    #[test]
    fn a_file_has_editors_the_reveal_and_its_own_links() {
        let link = |id: &str, url: &str| OpenLink {
            id: id.into(),
            label: id.into(),
            url: url.into(),
        };
        let ids = |t: &[Target]| t.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        let mut cfg = OpenIn {
            links: vec![
                link("dir", "idea://open?file={dir}"),
                link("file", "ed://open?f={file}"),
            ],
            ..OpenIn::default()
        };
        let t = file_targets("/w/a b/x#é.rs", "/w/a b", "b", &cfg, true);
        assert_eq!(ids(&t), ["vscode", "cursor", "zed", "files", "link:file"]);
        assert_eq!(
            t[0].url.as_deref(),
            Some("vscode://file/w/a%20b/x%23%C3%A9.rs")
        );
        assert_eq!(t[3].kind, "run");
        assert_eq!(t[3].label, reveal_label(std::env::consts::OS));
        cfg.hidden = vec!["zed".into(), "files".into(), "link:file".into()];
        let t = file_targets("/w/a/x", "/w/a", "b", &cfg, true);
        assert_eq!(ids(&t), ["vscode", "cursor"]);
        cfg.hidden.clear();
        let t = file_targets("/w/a/x", "/w/a", "b", &cfg, false);
        assert_eq!(ids(&t), ["vscode", "cursor", "zed", "link:file"]);
    }

    #[test]
    fn only_explorer_may_exit_with_one() {
        assert!(opener_succeeded("macos", Some(0)));
        assert!(opener_succeeded("windows", Some(0)));
        assert!(opener_succeeded("windows", Some(1)));
        assert!(!opener_succeeded("macos", Some(1)));
        assert!(!opener_succeeded("linux", Some(1)));
        assert!(!opener_succeeded("windows", Some(2)));
        assert!(!opener_succeeded("linux", None));
    }

    #[test]
    fn urls_are_encoded_and_devcontainer_only_in_the_container() {
        let t = url_targets("/Users/me/x herd/wt/SC-1", None);
        assert_eq!(
            t[0].url.as_deref(),
            Some("vscode://file/Users/me/x%20herd/wt/SC-1")
        );
        assert!(t.iter().all(|t| t.id != "devcontainer"));
        let t = url_targets("/w/SC-1", Some("ab12"));
        assert_eq!(
            t.last().unwrap().url.as_deref(),
            Some("vscode://vscode-remote/attached-container+61623132/w/SC-1")
        );
    }

    #[test]
    fn terminal_link_encodes_the_folder() {
        let t = terminal_link("/home/u/x herd/wt/a#b&c/é", Some("kitty"));
        assert_eq!(t.id, "terminal");
        assert_eq!(t.kind, "url");
        assert_eq!(
            t.url.as_deref(),
            Some("xherd-term://open?dir=/home/u/x%20herd/wt/a%23b%26c/%C3%A9&terminal=kitty")
        );
        let t = terminal_link("/w/app/fix", None);
        assert_eq!(t.url.as_deref(), Some("xherd-term://open?dir=/w/app/fix"));
        let t = terminal_link("/w/app/fix", Some(""));
        assert_eq!(t.url.as_deref(), Some("xherd-term://open?dir=/w/app/fix"));
    }

    #[test]
    fn user_links_replace_dir_and_agent() {
        let links = [OpenLink {
            id: "idea".into(),
            label: "IntelliJ IDEA".into(),
            url: "idea://open?file={dir}&name={agent}&again={dir}".into(),
        }];
        let t = user_links("/w/my app/a&b", "x/y z", None, &links);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].id, "link:idea");
        assert_eq!(t[0].label, "IntelliJ IDEA");
        assert_eq!(
            t[0].url.as_deref(),
            Some("idea://open?file=/w/my%20app/a%26b&name=x%2Fy%20z&again=/w/my%20app/a%26b")
        );
    }

    #[test]
    fn links_with_file_are_for_a_file_and_the_others_for_the_worktree() {
        let link = |id: &str, url: &str| OpenLink {
            id: id.into(),
            label: id.into(),
            url: url.into(),
        };
        let links = [
            link("dir", "idea://open?file={dir}"),
            link("file", "ed://open?f={file}&d={dir}&a={agent}&again={file}"),
        ];
        let t = user_links("/w/my app", "x/y", Some("/w/my app/a#é.rs"), &links);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].id, "link:file");
        assert_eq!(
            t[0].url.as_deref(),
            Some(
                "ed://open?f=/w/my%20app/a%23%C3%A9.rs&d=/w/my%20app&a=x%2Fy&again=/w/my%20app/a%23%C3%A9.rs"
            )
        );
        let t = user_links("/w/my app", "x/y", None, &links);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].id, "link:dir");
    }

    #[test]
    fn terminal_only_with_a_record_and_hidden_ids_go() {
        let ids = |t: Vec<Target>| t.into_iter().map(|t| t.id).collect::<Vec<_>>();
        let mut cfg = OpenIn {
            links: vec![OpenLink {
                id: "idea".into(),
                label: "IDEA".into(),
                url: "idea://open?file={dir}".into(),
            }],
            ..OpenIn::default()
        };
        assert_eq!(
            ids(agent_targets("/w/a/b", "b", None, &cfg, false, false)),
            ["vscode", "cursor", "zed", "link:idea"]
        );
        assert_eq!(
            ids(agent_targets("/w/a/b", "b", None, &cfg, true, false)),
            ["vscode", "cursor", "zed", "terminal", "link:idea"]
        );
        cfg.hidden = vec!["zed".into(), "terminal".into(), "link:idea".into()];
        assert_eq!(
            ids(agent_targets("/w/a/b", "b", None, &cfg, true, false)),
            ["vscode", "cursor"]
        );
    }

    #[test]
    fn the_files_entry_is_a_run_entry_and_can_be_hidden() {
        let ids = |t: Vec<Target>| t.into_iter().map(|t| t.id).collect::<Vec<_>>();
        let mut cfg = OpenIn::default();
        let t = agent_targets("/w/a/b", "b", None, &cfg, false, true);
        let f = t.iter().find(|t| t.id == "files").unwrap();
        assert_eq!((f.kind, f.url.as_deref()), ("run", None));
        assert_eq!(f.label, files_label(std::env::consts::OS));
        assert_eq!(ids(t), ["vscode", "cursor", "zed", "files"]);
        cfg.hidden = vec!["files".into()];
        assert_eq!(
            ids(agent_targets("/w/a/b", "b", None, &cfg, false, true)),
            ["vscode", "cursor", "zed"]
        );
    }

    #[test]
    fn pct_keeps_or_encodes_the_slash() {
        assert_eq!(pct_path("/a b/c"), "/a%20b/c");
        assert_eq!(pct_all("/a b/c"), "%2Fa%20b%2Fc");
        assert_eq!(pct_all("A-z_0.9~"), "A-z_0.9~");
    }

    #[test]
    fn record_round_trips_as_camel_case() {
        let r = HandlerRecord {
            version: 1,
            xherd: "0.3.0".into(),
            os: "linux".into(),
            terminals: vec!["konsole".into()],
            root: "/w/worktrees".into(),
            at: 5,
        };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["terminals"][0], "konsole");
        assert_eq!(serde_json::from_value::<HandlerRecord>(v).unwrap(), r);
    }

    /// A change to either script must bump `HANDLER_VERSION` (so installed
    /// handlers are offered the update) and then update these hashes.
    #[test]
    fn handler_version_is_pinned_to_the_scripts() {
        use sha2::{Digest, Sha256};
        let sha = |s: &str| hex::encode(Sha256::digest(s.as_bytes()));
        assert_eq!(
            (HANDLER_VERSION, sha(HANDLER_SH), sha(INSTALL_SH)),
            (
                2,
                "8e7d45fc2d953a469ad263540216f52069eadb82569a4c2556cbb620443ddca6".to_string(),
                "c827fca1d327bdcd6f3b0d6ba17bb501a77467570441ca9d17efd92ac9d21050".to_string()
            ),
            "a script changed: bump HANDLER_VERSION and update the pinned hashes"
        );
    }

    /// The installer's quoted heredoc ends at this line; the handler must not
    /// contain it.
    const HEREDOC_END: &str = "XHERD_HANDLER_EOF";

    #[test]
    fn the_handler_never_ends_the_heredoc() {
        assert!(!HANDLER_SH.contains(HEREDOC_END));
        assert_eq!(INSTALL_SH.matches(HEREDOC_END).count(), 2);
        assert_eq!(INSTALL_SH.matches("\n@HANDLER@\n").count(), 1);
    }

    #[test]
    fn handler_script_bakes_in_plain_values() {
        let s = handler_script("/home/me/x herd/worktrees/", "http://127.0.0.1:4740").unwrap();
        assert!(s.contains("\nroot='/home/me/x herd/worktrees'\n"));
        assert!(s.contains("\nreport_url='http://127.0.0.1:4740'\n"));
        assert!(s.contains(&format!("\nhandler_version='{HANDLER_VERSION}'\n")));
        assert!(s.contains(HANDLER_SH));
        // The handler's own text is not touched by the replacements.
        let rest = s.replace(HANDLER_SH, "");
        for p in [
            "@ROOT@",
            "@REPORT_URL@",
            "@VERSION@",
            "@XHERD@",
            "@HANDLER@",
        ] {
            assert!(!rest.contains(p), "{p} left");
        }
    }

    #[test]
    fn handler_script_refuses_what_breaks_the_quoting() {
        let url = "http://127.0.0.1:4740";
        for root in [
            "/a'b", "/a\"b", "/a\\b", "/a$b", "/a`b`", "/a\nb", "/a\tb", "/a\u{7f}", "", "rel",
        ] {
            assert!(handler_script(root, url).is_err(), "{root:?}");
        }
        for url in [
            "http://h'",
            "http://h$(x)",
            "http://h\n",
            "http://h x",
            "ftp://h",
            "h:1",
            "",
        ] {
            assert!(handler_script("/w", url).is_err(), "{url:?}");
        }
        assert!(handler_script("/w", "https://[::1]:4740/").is_ok());
    }
}
