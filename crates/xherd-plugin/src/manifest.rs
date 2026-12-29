//! `xherd-plugin.json` (R-502).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const MANIFEST_FILE: &str = "xherd-plugin.json";

/// Name of the check that says whether a plugin with a `login` is logged in.
pub const LOGIN_CHECK: &str = "login";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Runtime,
    Tracker,
    Host,
    Flow,
    Notifier,
    Toolchain,
    Panel,
    /// A Herd view: static files shown in a sandboxed frame (`data.view`).
    View,
    /// A model provider: fields and the env a runtime gets (`data.fields`,
    /// `data.runtimes`, R1).
    Provider,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    pub key: String,
    #[serde(default)]
    pub label: String,
    /// `string`, `number`, `boolean`, `select`… (validated by the UI form).
    #[serde(rename = "type", default = "default_setting_type")]
    pub kind: String,
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub required: bool,
}

fn default_setting_type() -> String {
    "string".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub name: String,
    pub argv: Vec<String>,
    /// Command that fixes a failed check (offered in Setup checks).
    #[serde(default)]
    pub fix: Option<Vec<String>>,
    #[serde(default)]
    pub optional: bool,
}

/// A command-line tool the plugin needs (R-691). It becomes a check named
/// `requires:<name>`; when it fails, the container offers `install` from the
/// UI (in a terminal, into the agents' home) and a native run shows
/// `instructions` for its OS (xherd never installs on the host, R-653).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Requirement {
    /// The binary's name.
    pub name: String,
    /// How to tell it is there; default: `command -v <name>`.
    #[serde(default)]
    pub check: Option<Vec<String>>,
    /// argv that installs it, run in the container only.
    #[serde(default)]
    pub install: Option<Vec<String>>,
    /// Text by OS (`macos`, `linux`, `any`) for a native run.
    #[serde(default)]
    pub instructions: BTreeMap<String, String>,
    /// A missing optional tool is reported but never blocks.
    #[serde(default)]
    pub optional: bool,
    /// Pinned version (`X.Y.Z`) `install` fetches; an older installed one is
    /// replaced. Passed to `install` as `XHERD_INSTALL_VERSION`.
    #[serde(default)]
    pub version: Option<String>,
    /// SHA-256 (hex) of the artifact by CPU (`x86_64`, `aarch64`); passed to
    /// `install` as `XHERD_INSTALL_SHA256`. Needs `version`.
    #[serde(default)]
    pub sha256: BTreeMap<String, String>,
}

/// CPUs a requirement's `sha256` may name.
const ARCHES: [&str; 2] = ["x86_64", "aarch64"];

static SEMVER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+\.\d+\.\d+").unwrap());

/// The first `X.Y.Z` in a tool's `--version` output.
pub fn version_in(out: &str) -> Option<&str> {
    SEMVER.find(out).map(|m| m.as_str())
}

impl Requirement {
    /// The environment an `install` argv gets: `XHERD_INSTALL_VERSION`,
    /// `XHERD_INSTALL_ARCH` and `XHERD_INSTALL_SHA256` (the digest for `arch`).
    pub fn install_env(&self, arch: &str) -> Vec<(String, String)> {
        vec![
            (
                "XHERD_INSTALL_VERSION".into(),
                self.version.clone().unwrap_or_default(),
            ),
            ("XHERD_INSTALL_ARCH".into(), arch.into()),
            (
                "XHERD_INSTALL_SHA256".into(),
                self.sha256.get(arch).cloned().unwrap_or_default(),
            ),
        ]
    }

    /// The check this requirement stands for.
    pub fn as_check(&self) -> Check {
        Check {
            name: format!("{REQUIRES_PREFIX}{}", self.name),
            argv: self.check.clone().unwrap_or_else(|| {
                vec![
                    "sh".into(),
                    "-c".into(),
                    r#"command -v "$1" >/dev/null 2>&1 || { echo "$1 not found" >&2; exit 1; }"#
                        .into(),
                    "_".into(),
                    self.name.clone(),
                ]
            }),
            fix: None,
            optional: self.optional,
        }
    }

    /// The instructions for `os` (`std::env::consts::OS`), else `any`.
    pub fn instructions_for(&self, os: &str) -> Option<&str> {
        self.instructions
            .get(os)
            .or_else(|| self.instructions.get("any"))
            .map(String::as_str)
    }
}

/// Prefix of the check name a [`Requirement`] makes.
pub const REQUIRES_PREFIX: &str = "requires:";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub name: String,
    pub kind: Kind,
    pub version: String,
    #[serde(rename = "min_xherd_version", alias = "minXherdVersion", default)]
    pub min_xherd_version: Option<String>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub description: String,
    /// Not run against the real thing yet: the UI says so (#363).
    #[serde(default)]
    pub experimental: bool,
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// Kind-specific data (runtime drivers, tracker key pattern, …).
    #[serde(default)]
    pub data: Map<String, Value>,
    /// Prompt fragments by name.
    #[serde(default)]
    pub instructions: BTreeMap<String, String>,
    /// Command name → argv.
    #[serde(default)]
    pub commands: BTreeMap<String, Vec<String>>,
    /// Event name → argv; output ignored.
    #[serde(default)]
    pub hooks: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub checks: Vec<Check>,
    /// Tools the plugin needs (R-691).
    #[serde(default)]
    pub requires: Vec<Requirement>,
    /// Interactive login (runs in a terminal the UI shows). Its status is a
    /// check named [`LOGIN_CHECK`].
    #[serde(default)]
    pub login: Option<Vec<String>>,
    /// Install-time build argv.
    #[serde(default)]
    pub build: Option<Vec<String>>,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
}

fn default_timeout() -> u64 {
    60
}

static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").unwrap());

/// `X.Y.Z` (pre-release and build suffixes ignored) as a comparable tuple.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().trim_start_matches('v').split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    let v = (
        it.next()??,
        it.next().unwrap_or(Some(0))?,
        it.next().unwrap_or(Some(0))?,
    );
    it.next().is_none().then_some(v)
}

impl Manifest {
    /// The checks the plugin declares and those its requirements make.
    pub fn all_checks(&self) -> Vec<Check> {
        self.checks
            .iter()
            .cloned()
            .chain(self.requires.iter().map(Requirement::as_check))
            .collect()
    }

    pub fn parse(json: &str) -> Result<Manifest, String> {
        let m: Manifest =
            serde_json::from_str(json).map_err(|e| format!("{MANIFEST_FILE}: {e}"))?;
        m.validate(None)?;
        Ok(m)
    }

    pub fn load(dir: &Path) -> Result<Manifest, String> {
        let file = dir.join(MANIFEST_FILE);
        let json =
            std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let m: Manifest =
            serde_json::from_str(&json).map_err(|e| format!("{}: {e}", file.display()))?;
        m.validate(Some(dir))?;
        Ok(m)
    }

    /// Structural checks. With `root`, `./x` programs must resolve inside it.
    pub fn validate(&self, root: Option<&Path>) -> Result<(), String> {
        if !NAME.is_match(&self.name) {
            return Err(format!("name {:?} must match {}", self.name, NAME.as_str()));
        }
        // `secrets.json` keeps the Git-access host tokens and the Web Push key
        // under these keys, in the plugins' namespace: a plugin of that name
        // would read them.
        if self.name == xherd_core::config::GIT_SECRETS
            || self.name == xherd_core::config::PUSH_SECRETS
        {
            return Err(format!("name {:?} is reserved", self.name));
        }
        if parse_version(&self.version).is_none() {
            return Err(format!("version {:?} is not X.Y.Z", self.version));
        }
        if let Some(min) = &self.min_xherd_version {
            let need = parse_version(min)
                .ok_or_else(|| format!("min_xherd_version {min:?} is not X.Y.Z"))?;
            let have = parse_version(xherd_core::VERSION).expect("own version");
            if need > have {
                return Err(format!(
                    "requires xherd {min} or newer (this is {})",
                    xherd_core::VERSION
                ));
            }
        }
        if self.timeout_seconds == 0 {
            return Err("timeoutSeconds must be > 0".into());
        }
        let mut keys = std::collections::HashSet::new();
        for s in &self.settings {
            if !keys.insert(&s.key) {
                return Err(format!("setting {:?} is declared twice", s.key));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for r in &self.requires {
            let plain = !r.name.is_empty()
                && r.name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
            if !plain || !seen.insert(&r.name) {
                return Err(format!("requires {:?}: not a plain, unique name", r.name));
            }
            if let Some(i) = &r.install
                && i.first().is_none_or(|p| p.starts_with("./"))
            {
                return Err(format!(
                    "requires {}: install must name a program on PATH",
                    r.name
                ));
            }
            if let Some(v) = &r.version
                && !SEMVER.find(v).is_some_and(|m| m.as_str() == v)
            {
                return Err(format!("requires {}: version {v:?} is not X.Y.Z", r.name));
            }
            if !r.sha256.is_empty() && r.version.is_none() {
                return Err(format!("requires {}: sha256 needs a version", r.name));
            }
            for (arch, sum) in &r.sha256 {
                if !ARCHES.contains(&arch.as_str()) {
                    return Err(format!("requires {}: unknown arch {arch:?}", r.name));
                }
                if sum.len() != 64 || !sum.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')) {
                    return Err(format!(
                        "requires {}: sha256 for {arch} is not 64 lowercase hex digits",
                        r.name
                    ));
                }
            }
            for t in r.instructions.values().chain(r.install.iter().flatten()) {
                if t.chars().any(|c| c.is_control() && c != '\n') {
                    return Err(format!("requires {}: control character", r.name));
                }
            }
        }
        if matches!(self.kind, Kind::View | Kind::Flow) {
            let runs = !self.commands.is_empty()
                || !self.hooks.is_empty()
                || !self.checks.is_empty()
                || (self.kind == Kind::View && !self.requires.is_empty())
                || self.login.is_some()
                || self.build.is_some()
                || !self.instructions.is_empty();
            if runs {
                return Err(if self.kind == Kind::View {
                    "a view plugin has files only: no commands, hooks, checks, \
                     requires, login, build or instructions"
                        .to_string()
                } else {
                    "a flow plugin has files only, but for requires: no commands, hooks, \
                     checks, login, build or instructions"
                        .to_string()
                });
            }
            if self.kind == Kind::View {
                view_entry(self)?;
            } else {
                flow_data(self)?;
            }
        }
        if self.kind == Kind::Provider {
            crate::provider::Provider::of(self)?;
        }
        let argvs = self
            .commands
            .iter()
            .map(|(n, a)| (format!("command {n}"), a))
            .chain(self.hooks.iter().map(|(n, a)| (format!("hook {n}"), a)))
            .chain(
                self.checks
                    .iter()
                    .map(|c| (format!("check {}", c.name), &c.argv)),
            )
            .chain(self.requires.iter().filter_map(|r| {
                r.check
                    .as_ref()
                    .map(|c| (format!("requires {}", r.name), c))
            }))
            .chain(
                self.checks
                    .iter()
                    .filter_map(|c| c.fix.as_ref().map(|f| (format!("fix {}", c.name), f))),
            )
            .chain(self.build.iter().map(|b| ("build".to_string(), b)));
        for (what, argv) in argvs {
            let Some(prog) = argv.first() else {
                return Err(format!("{what}: empty argv"));
            };
            if let Some(rel) = prog.strip_prefix("./") {
                if Path::new(rel)
                    .components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
                {
                    return Err(format!(
                        "{what}: {prog:?} must stay inside the plugin folder"
                    ));
                }
                if let Some(root) = root
                    && !root.join(rel).is_file()
                {
                    return Err(format!("{what}: {prog:?} not found in the plugin folder"));
                }
            }
        }
        Ok(())
    }
}

/// The HTML file a view plugin shows (`data.view.entry`), relative to its
/// folder: plain segments only, ending in `.html`.
pub fn view_entry(m: &Manifest) -> Result<&str, String> {
    let entry = m
        .data
        .get("view")
        .and_then(|v| v.get("entry"))
        .and_then(Value::as_str)
        .ok_or("data.view.entry is missing")?;
    match crate::view::clean_path(entry) {
        Some(e) if e.ends_with(".html") => Ok(e),
        _ => Err(format!(
            "data.view.entry {entry:?} must be a relative .html path inside the plugin folder"
        )),
    }
}

/// `data.flow` of a flow plugin: the pack folder, an optional agents file and
/// the default stage assignments (`flow` → `stage` → agent).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlowData {
    pub pack: String,
    #[serde(default)]
    pub agents: Option<String>,
    #[serde(default)]
    pub assignments: BTreeMap<String, BTreeMap<String, DefaultAssignment>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DefaultAssignment {
    pub agent: String,
    #[serde(default)]
    pub human: bool,
}

/// Parse `data.flow` and check that `pack` and `agents` are plain relative
/// paths inside the plugin folder.
pub fn flow_data(m: &Manifest) -> Result<FlowData, String> {
    let raw = m.data.get("flow").ok_or("data.flow is missing")?;
    let flow: FlowData =
        serde_json::from_value(raw.clone()).map_err(|e| format!("data.flow: {e}"))?;
    for (key, path) in [("pack", Some(&flow.pack)), ("agents", flow.agents.as_ref())] {
        if let Some(p) = path
            && crate::view::clean_path(p).is_none()
        {
            return Err(format!(
                "data.flow.{key} {p:?} must be a relative path inside the plugin folder"
            ));
        }
    }
    Ok(flow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_plugins_have_files_only_and_a_plain_pack() {
        let flow = |extra: &str, data: &str| {
            Manifest::parse(&format!(
                r#"{{"name": "acme-sdd", "kind": "flow", "version": "0.1.0",
                    "data": {{"flow": {data}}}{extra}}}"#
            ))
        };
        let ok = r#"{"pack": "pack", "agents": "agents.json", "assignments":
            {"feature": {"design": {"agent": "architect", "human": true},
                         "plan": {"agent": "planner"}}}}"#;
        let m = flow("", ok).unwrap();
        let d = flow_data(&m).unwrap();
        assert_eq!(d.pack, "pack");
        assert_eq!(d.agents.as_deref(), Some("agents.json"));
        assert!(d.assignments["feature"]["design"].human);
        assert!(!d.assignments["feature"]["plan"].human);
        assert!(flow("", r#"{"pack": "pack"}"#).is_ok());
        let m = flow(
            r#", "requires": [{"name": "rsvg-convert", "optional": true}]"#,
            ok,
        )
        .unwrap();
        assert_eq!(m.requires[0].name, "rsvg-convert");
        for extra in [
            r#", "commands": {"x": ["true"]}"#,
            r#", "hooks": {"x": ["true"]}"#,
            r#", "checks": [{"name": "c", "argv": ["true"]}]"#,
            r#", "login": ["true"]"#,
            r#", "build": ["true"]"#,
            r#", "instructions": {"a": "b"}"#,
        ] {
            let err = flow(extra, ok).unwrap_err();
            assert!(err.contains("files only"), "{extra}: {err}");
        }
        for pack in ["../x", "/x", ".hidden", "a//b", ""] {
            let err = flow("", &format!(r#"{{"pack": {pack:?}}}"#)).unwrap_err();
            assert!(err.contains("data.flow.pack"), "{pack}: {err}");
        }
        let err = flow("", r#"{"pack": "p", "agents": "../a.json"}"#).unwrap_err();
        assert!(err.contains("data.flow.agents"), "{err}");
        let err = flow("", r#"{"pack": "p", "extra": 1}"#).unwrap_err();
        assert!(err.contains("extra"), "{err}");
        let none = r#"{"name": "acme-sdd", "kind": "flow", "version": "0.1.0"}"#;
        assert!(Manifest::parse(none).unwrap_err().contains("missing"));
    }

    const OK: &str = r#"{
        "name": "github", "kind": "host", "version": "1.2.0", "min_xherd_version": "0.1.0",
        "settings": [{"key": "token", "secret": true}, {"key": "draft", "type": "boolean", "default": true}],
        "commands": {"pr-for-branch": ["gh", "pr", "view"]},
        "checks": [{"name": "gh", "argv": ["gh", "--version"]}]
    }"#;

    #[test]
    fn parses_and_defaults() {
        let m = Manifest::parse(OK).unwrap();
        assert_eq!(m.kind, Kind::Host);
        assert_eq!(m.timeout_seconds, 60);
        assert!(m.settings[0].secret);
        assert_eq!(m.settings[1].default, Some(Value::Bool(true)));
    }

    #[test]
    fn rejects_bad_manifests() {
        let bad = |patch: &str| {
            let mut v: Value = serde_json::from_str(OK).unwrap();
            let p: Value = serde_json::from_str(patch).unwrap();
            for (k, val) in p.as_object().unwrap() {
                v[k] = val.clone();
            }
            Manifest::parse(&v.to_string()).unwrap_err()
        };
        assert!(bad(r#"{"name": "Bad Name"}"#).contains("name"));
        assert!(bad(r#"{"version": "one"}"#).contains("version"));
        assert!(bad(r#"{"min_xherd_version": "999.0.0"}"#).contains("requires xherd"));
        assert!(bad(r#"{"commands": {"x": []}}"#).contains("empty argv"));
        assert!(bad(r#"{"commands": {"x": ["./../evil"]}}"#).contains("inside"));
        assert!(bad(r#"{"kind": "spaceship"}"#).contains("unknown variant"));
    }

    #[test]
    fn view_plugins_have_files_only_and_a_plain_entry() {
        let view = |extra: &str, entry: &str| {
            Manifest::parse(&format!(
                r#"{{"name": "v", "kind": "view", "version": "0.1.0",
                    "data": {{"view": {{"entry": {entry:?}}}}}{extra}}}"#
            ))
        };
        let m = view("", "index.html").unwrap();
        assert_eq!(m.kind, Kind::View);
        assert_eq!(view_entry(&m), Ok("index.html"));
        assert!(view("", "sub/page.html").is_ok());
        for extra in [
            r#", "commands": {"x": ["true"]}"#,
            r#", "hooks": {"x": ["true"]}"#,
            r#", "checks": [{"name": "c", "argv": ["true"]}]"#,
            r#", "requires": [{"name": "jq"}]"#,
            r#", "login": ["true"]"#,
            r#", "build": ["true"]"#,
            r#", "instructions": {"a": "b"}"#,
        ] {
            let err = view(extra, "index.html").unwrap_err();
            assert!(err.contains("files only"), "{extra}: {err}");
        }
        for entry in [
            "../x.html",
            "/x.html",
            "a\\b.html",
            "x.js",
            "a//b.html",
            "",
            "./x.html",
        ] {
            let err = view("", entry).unwrap_err();
            assert!(err.contains("entry"), "{entry}: {err}");
        }
        let none = r#"{"name": "v", "kind": "view", "version": "0.1.0"}"#;
        assert!(Manifest::parse(none).unwrap_err().contains("missing"));
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("v1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("1.2.3-rc.1"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.x"), None);
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
    }

    #[test]
    fn requirements_become_checks_and_say_how_to_install() {
        let m = Manifest::parse(
            r#"{"name": "p", "kind": "host", "version": "0.1.0",
                "checks": [{"name": "c", "argv": ["true"]}],
                "requires": [{"name": "glab", "optional": true,
                    "install": ["sh", "-c", "echo hi"],
                    "instructions": {"macos": "brew install glab", "any": "see the docs"}}]}"#,
        )
        .unwrap();
        let names: Vec<_> = m.all_checks().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["c", "requires:glab"]);
        let r = &m.requires[0];
        assert!(r.as_check().optional);
        assert_eq!(r.as_check().argv.last().map(String::as_str), Some("glab"));
        assert_eq!(r.instructions_for("macos"), Some("brew install glab"));
        assert_eq!(r.instructions_for("linux"), Some("see the docs"));
    }

    #[test]
    fn the_git_secrets_name_is_reserved() {
        let m = r#"{"name": "git", "kind": "host", "version": "0.1.0",
            "settings": [{"key": "github.com", "secret": true}]}"#;
        assert!(Manifest::parse(m).unwrap_err().contains("reserved"));
    }

    #[test]
    fn the_push_secrets_name_is_reserved() {
        let m = r#"{"name": "push", "kind": "host", "version": "0.1.0",
            "settings": [{"key": "vapidPkcs8", "secret": true}]}"#;
        assert!(Manifest::parse(m).unwrap_err().contains("reserved"));
    }

    #[test]
    fn bad_requirements_are_refused() {
        for bad in [
            r#"{"name": "a b"}"#,
            r#"{"name": "x", "install": ["./local.sh"]}"#,
            r#"{"name": "x", "install": []}"#,
            r#"{"name": "x", "instructions": {"any": "a\u0007b"}}"#,
            r#"{"name": "x", "unknown": 1}"#,
        ] {
            let m = format!(
                r#"{{"name": "p", "kind": "host", "version": "0.1.0", "requires": [{bad}]}}"#
            );
            assert!(Manifest::parse(&m).is_err(), "{bad}");
        }
        let twice = r#"{"name": "p", "kind": "host", "version": "0.1.0",
            "requires": [{"name": "x"}, {"name": "x"}]}"#;
        assert!(Manifest::parse(twice).is_err());
    }

    fn with_requires(req: &str) -> Result<Manifest, String> {
        Manifest::parse(&format!(
            r#"{{"name": "p", "kind": "runtime", "version": "0.1.0", "requires": [{req}]}}"#
        ))
    }

    #[test]
    fn requirement_pins_are_validated() {
        let sum = "ab".repeat(32);
        let ok = format!(
            r#"{{"name": "x", "version": "2.1.319", "sha256": {{"x86_64": "{sum}", "aarch64": "{sum}"}}}}"#
        );
        let m = with_requires(&ok).unwrap();
        assert_eq!(m.requires[0].version.as_deref(), Some("2.1.319"));
        assert!(with_requires(r#"{"name": "x"}"#).is_ok());
        let err = |req: String| with_requires(&req).unwrap_err();
        assert!(err(r#"{"name": "x", "version": "latest"}"#.into()).contains("X.Y.Z"));
        assert!(err(r#"{"name": "x", "version": "1.2.3; rm"}"#.into()).contains("X.Y.Z"));
        assert!(
            err(format!(
                r#"{{"name": "x", "sha256": {{"x86_64": "{sum}"}}}}"#
            ))
            .contains("needs a version")
        );
        assert!(
            err(format!(
                r#"{{"name": "x", "version": "1.0.0", "sha256": {{"riscv": "{sum}"}}}}"#
            ))
            .contains("unknown arch")
        );
        assert!(
            err(r#"{"name": "x", "version": "1.0.0", "sha256": {"x86_64": "XYZ"}}"#.into())
                .contains("64 lowercase hex")
        );
    }

    #[test]
    fn version_in_finds_the_first_triple() {
        assert_eq!(version_in("2.1.319 (Claude Code)"), Some("2.1.319"));
        assert_eq!(version_in("codex-cli 0.167.2"), Some("0.167.2"));
        assert_eq!(version_in("1.19.0\n"), Some("1.19.0"));
        assert_eq!(version_in("no version"), None);
    }

    #[test]
    fn install_env_carries_version_arch_and_digest() {
        let sum = "cd".repeat(32);
        let m = with_requires(&format!(
            r#"{{"name": "x", "version": "1.0.0", "sha256": {{"aarch64": "{sum}"}}}}"#
        ))
        .unwrap();
        let env: BTreeMap<_, _> = m.requires[0].install_env("aarch64").into_iter().collect();
        assert_eq!(env["XHERD_INSTALL_VERSION"], "1.0.0");
        assert_eq!(env["XHERD_INSTALL_ARCH"], "aarch64");
        assert_eq!(env["XHERD_INSTALL_SHA256"], sum);
        let none: BTreeMap<_, _> = m.requires[0].install_env("x86_64").into_iter().collect();
        assert_eq!(none["XHERD_INSTALL_SHA256"], "");
    }
}
