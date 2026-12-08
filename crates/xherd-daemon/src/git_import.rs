//! Import from the user's own gitconfig (R10, R11, R12a): what xherd can take
//! from it (identity, owner rules, host rows) and what it skips, and why.
//! Nothing is saved here; the UI fills its forms with the answer.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use xherd_core::config::{Credential, GitHost};
use xherd_core::gitconfig::{Entry, parse};

/// Files larger than this are skipped, not parsed.
pub const MAX_FILE: usize = 64 * 1024;
/// How deep includes are followed.
const MAX_DEPTH: usize = 10;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Import {
    pub identity: Option<Identity>,
    pub rules: Vec<Rule>,
    pub hosts: Vec<Host>,
    pub skipped: Vec<Skipped>,
    /// Whether the root (or a file it includes) includes xherd's managed
    /// gitconfig; `None` when includes are not followed.
    pub includes_managed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rule {
    pub scope: String,
    pub name: String,
    pub email: String,
    pub from: String,
}

/// A host row in the `GitHost` wire shape, plus the file it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Host {
    #[serde(flatten)]
    pub host: GitHost,
    pub from: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    pub item: String,
    pub reason: String,
}

struct Walk<'a> {
    read: &'a dyn Fn(&Path) -> Option<String>,
    follow: bool,
    managed: Option<&'a Path>,
    home: &'a Path,
    seen: HashSet<PathBuf>,
    name: Option<String>,
    email: Option<String>,
    out: Import,
}

/// Maps the gitconfig at `root` (read through `read`) to what xherd can take.
/// `follow` reads `include.path` and `includeIf` files (`~/` is `home`, a
/// relative path the including file's folder); `managed` (xherd's own file) is
/// never read, only noted. Values holding a credential are skipped and never
/// copied.
pub fn map(
    root: &Path,
    read: &dyn Fn(&Path) -> Option<String>,
    follow: bool,
    managed: Option<&Path>,
    home: &Path,
) -> Import {
    let mut w = Walk {
        read,
        follow,
        managed,
        home,
        seen: HashSet::new(),
        name: None,
        email: None,
        out: Import {
            includes_managed: (follow && managed.is_some()).then_some(false),
            ..Import::default()
        },
    };
    w.file(root, 0);
    match (w.name.take(), w.email.take()) {
        (Some(name), Some(email)) => w.out.identity = Some(Identity { name, email }),
        (None, None) => {}
        _ => w.skip("user", "needs both user.name and user.email"),
    }
    w.out
}

impl Walk<'_> {
    fn skip(&mut self, item: &str, reason: &str) {
        if !self.out.skipped.iter().any(|s| s.item == item) {
            self.out.skipped.push(Skipped {
                item: item.into(),
                reason: reason.into(),
            });
        }
    }

    fn shown(&self, p: &Path) -> String {
        match p.strip_prefix(self.home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => p.display().to_string(),
        }
    }

    fn resolve(&self, value: &str, from: &Path) -> PathBuf {
        if let Some(rest) = value.strip_prefix("~/") {
            self.home.join(rest)
        } else {
            from.parent().unwrap_or(Path::new("/")).join(value)
        }
    }

    /// Reads and parses one file; `None` (with a skipped item) when it cannot.
    fn load(&mut self, path: &Path) -> Option<Vec<Entry>> {
        let shown = self.shown(path);
        let Some(text) = (self.read)(path) else {
            self.skip(&shown, "file not found");
            return None;
        };
        if text.len() > MAX_FILE {
            self.skip(&shown, "larger than 64 KiB");
            return None;
        }
        match parse(&text) {
            Ok(entries) => Some(entries),
            Err(e) => {
                self.skip(&shown, &format!("not readable: {e}"));
                None
            }
        }
    }

    fn file(&mut self, path: &Path, depth: usize) {
        if depth > MAX_DEPTH {
            self.skip(&self.shown(path), "includes nested too deep");
            return;
        }
        if !self.seen.insert(path.to_path_buf()) {
            return;
        }
        let Some(entries) = self.load(path) else {
            return;
        };
        let from = self.shown(path);
        for e in &entries {
            self.entry(e, path, &from, depth);
        }
    }

    fn entry(&mut self, e: &Entry, path: &Path, from: &str, depth: usize) {
        let value = e.value.as_deref().unwrap_or("");
        if holds_credential(value) || e.subsection.as_deref().is_some_and(holds_credential) {
            self.skip(&format!("{}.{}", e.section, e.key), "holds a credential");
            return;
        }
        let sub = e.subsection.as_deref();
        match (e.section.as_str(), sub, e.key.as_str()) {
            ("user", None, "name") => self.name = Some(value.into()),
            ("user", None, "email") => self.email = Some(value.into()),
            ("include", None, "path") => self.include(value, path, depth),
            ("includeif", Some(cond), "path") => self.include_if(cond, value, path),
            ("credential", Some(url), key) => self.credential(url, key, value, from),
            ("credential", None, "helper") => self.skip(
                "credential.helper",
                &format!("helper {} is not available to agents", helper_name(value)),
            ),
            ("http", Some(url), "sslcainfo") => self.ca(url, value, path, from),
            ("url", Some(base), "insteadof") => self.rewrite(base, value, from),
            ("commit" | "tag", _, "gpgsign") | ("user", _, "signingkey") | ("gpg", _, _) => {
                self.skip("commit signing", "commit signing is never imported")
            }
            ("alias", _, _) => self.skip("alias.*", "aliases are not used by agents"),
            (s, _, _) => self.skip(&format!("{s}.*"), "not part of Git access"),
        }
    }

    fn include(&mut self, value: &str, path: &Path, depth: usize) {
        let target = self.resolve(value, path);
        if self.managed == Some(target.as_path()) {
            self.out.includes_managed = Some(true);
            return;
        }
        if !self.follow {
            self.skip(
                &format!("include {value}"),
                "includes of a pasted or mounted file are not followed",
            );
            return;
        }
        self.file(&target, depth + 1);
    }

    fn include_if(&mut self, cond: &str, value: &str, path: &Path) {
        let item = format!("includeIf {cond}");
        let Some(pattern) = cond.strip_prefix("hasconfig:remote.*.url:") else {
            let reason = if cond.starts_with("gitdir") {
                "gitdir rules do not match worktree paths"
            } else {
                "only hasconfig:remote.*.url rules are imported"
            };
            self.skip(&item, reason);
            return;
        };
        let Some(scope) = scope_of(pattern) else {
            self.skip(&item, "scope not expressible");
            return;
        };
        if !self.follow {
            self.skip(
                &item,
                "includes of a pasted or mounted file are not followed",
            );
            return;
        }
        let target = self.resolve(value, path);
        if self.managed == Some(target.as_path()) || !self.seen.insert(target.clone()) {
            return;
        }
        let Some(entries) = self.load(&target) else {
            return;
        };
        let get = |k: &str| {
            entries
                .iter()
                .rev()
                .find(|e| e.section == "user" && e.subsection.is_none() && e.key == k)
                .and_then(|e| e.value.clone())
        };
        match (get("name"), get("email")) {
            (Some(name), Some(email)) => self.out.rules.push(Rule {
                scope,
                name,
                email,
                from: self.shown(&target),
            }),
            _ => self.skip(&item, "its file sets no user.name and user.email"),
        }
    }

    fn host_mut(&mut self, host: &str, from: &str) -> &mut GitHost {
        let i = match self.out.hosts.iter().position(|h| h.host.host == host) {
            Some(i) => i,
            None => {
                self.out.hosts.push(Host {
                    host: GitHost {
                        host: host.into(),
                        protocols: vec!["https".into(), "ssh".into()],
                        credential: Credential::None,
                        provider: None,
                        username: None,
                        ca_file: None,
                        prefer_https: false,
                        prefer_ssh: false,
                    },
                    from: from.into(),
                });
                self.out.hosts.len() - 1
            }
        };
        &mut self.out.hosts[i].host
    }

    fn credential(&mut self, url: &str, key: &str, value: &str, from: &str) {
        let Some(host) = https_host(url) else {
            self.skip(&format!("credential \"{url}\""), "not an https host");
            return;
        };
        match key {
            "helper" if value.is_empty() => {}
            "helper" => {
                // The built-in provider plugins whose CLI logs in (`login` argv).
                let provider = if value.contains("glab auth") {
                    Some("gitlab")
                } else if value.contains("gh auth") {
                    Some("github")
                } else {
                    None
                };
                match provider {
                    Some(p) => {
                        let h = self.host_mut(&host, from);
                        h.credential = Credential::Provider;
                        h.provider = Some(p.into());
                    }
                    None => {
                        self.host_mut(&host, from);
                        self.skip(
                            &format!("credential \"{url}\".helper"),
                            &format!("helper {} is not available to agents", helper_name(value)),
                        );
                    }
                }
            }
            "username" => self.host_mut(&host, from).username = Some(value.into()),
            _ => self.skip("credential.*", "not part of Git access"),
        }
    }

    fn ca(&mut self, url: &str, value: &str, path: &Path, from: &str) {
        let Some(host) = https_host(url) else {
            self.skip(&format!("http \"{url}\".sslCAInfo"), "not an https host");
            return;
        };
        let file = self.resolve(value, path);
        if (self.read)(&file).is_none() {
            self.skip(&format!("http \"{url}\".sslCAInfo"), "file not found");
            return;
        }
        self.host_mut(&host, from).ca_file = Some(file.display().to_string());
    }

    fn rewrite(&mut self, base: &str, value: &str, from: &str) {
        if let Some(host) = https_host(base)
            && value == format!("git@{host}:")
        {
            self.host_mut(&host, from).prefer_https = true;
        } else if let Some(host) = base.strip_prefix("git@").and_then(|r| r.strip_suffix(':'))
            && value.trim_end_matches('/') == format!("https://{host}")
        {
            self.host_mut(host, from).prefer_ssh = true;
        } else {
            self.skip(
                &format!("url \"{base}\".insteadOf"),
                "only https ↔ git@ rewrites of a whole host are imported",
            );
        }
    }
}

/// `https://host[/…]` → `host`.
fn https_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split('/').next().unwrap_or("");
    (!host.is_empty()).then(|| host.to_string())
}

/// The helper's program name: `!/usr/bin/foo get` → `foo`.
fn helper_name(value: &str) -> &str {
    let first = value.trim_start_matches('!').split_whitespace().next();
    first.map_or("", |f| f.rsplit('/').next().unwrap_or(f))
}

/// A URL with a password in it: `scheme://user:secret@…`.
fn holds_credential(value: &str) -> bool {
    value.match_indices("://").any(|(i, _)| {
        let authority = value[i + 3..].split('/').next().unwrap_or("");
        authority.split_once('@').is_some_and(|(userinfo, _)| {
            userinfo
                .split_once(':')
                .is_some_and(|(u, p)| !u.is_empty() && !p.is_empty())
        })
    })
}

/// The owner scope of a `hasconfig:remote.*.url:` pattern:
/// `https://github.com/acme/**` and `git@github.com:acme/**` → `github.com/acme`.
/// `None` when a glob is left in it.
fn scope_of(pattern: &str) -> Option<String> {
    let (rest, scheme) = match pattern.split_once("://") {
        Some((_, r)) => (r, true),
        None => (pattern, false),
    };
    let rest = match rest.split_once('@') {
        Some((user, r)) if !user.contains('/') => r,
        _ => rest,
    };
    let mut s = if scheme {
        rest.to_string()
    } else {
        rest.replacen(':', "/", 1)
    };
    loop {
        let before = s.len();
        for suffix in ["/**", "/*", ".git", "/"] {
            if let Some(t) = s.strip_suffix(suffix) {
                s = t.to_string();
            }
        }
        if s.len() == before {
            break;
        }
    }
    let globbed = s.contains(['*', '?', '[']);
    (!s.is_empty() && !globbed).then_some(s)
}

impl crate::Daemon {
    /// R10, R11: `POST /git/import`. Pasted `text` is mapped alone (its
    /// includes are not followed); otherwise the container reads the mounted
    /// `USER_GITCONFIG` (includes not followed: they name the host's paths)
    /// and a native daemon the user's global gitconfig (`~/.gitconfig`, else
    /// `$XDG_CONFIG_HOME/git/config`), following includes. Files are read as
    /// the agents' user. `source` is `pasted`, `mounted`, `global` or `none`
    /// (no file). Nothing is saved.
    pub async fn git_import(
        &self,
        text: Option<String>,
    ) -> Result<serde_json::Value, crate::ActionError> {
        use xherd_core::runner::{agent_env, read_file};
        let read_text = |p: &Path| {
            let p = p.to_path_buf();
            async move {
                read_file(&p)
                    .await
                    .ok()
                    .flatten()
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
            }
        };
        let home = PathBuf::from(agent_env("HOME").unwrap_or_else(|| "/".into()));
        let candidates = if text.is_some() {
            vec![]
        } else if self.sandbox {
            vec![PathBuf::from(xherd_core::container::USER_GITCONFIG)]
        } else {
            let xdg = agent_env("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"));
            vec![home.join(".gitconfig"), xdg.join("git/config")]
        };
        let (source, root, follow) = match &text {
            Some(t) if t.len() > MAX_FILE => {
                return Err(crate::ActionError {
                    code: "too_large",
                    message: "the pasted gitconfig is larger than 64 KiB".into(),
                });
            }
            Some(_) => ("pasted", PathBuf::from("pasted"), false),
            None => {
                let mut found = None;
                for p in candidates {
                    if read_text(&p).await.is_some() {
                        found = Some(p);
                        break;
                    }
                }
                match found {
                    Some(p) if self.sandbox => ("mounted", p, false),
                    Some(p) => ("global", p, true),
                    None => {
                        let mut v = serde_json::to_value(Import::default()).unwrap_or_default();
                        v["source"] = "none".into();
                        return Ok(v);
                    }
                }
            }
        };
        let pasted = text;
        let managed = self.gitconfig_path();
        let rt = tokio::runtime::Handle::current();
        let import = tokio::task::spawn_blocking(move || {
            let read = |p: &Path| match &pasted {
                Some(t) if p == root => Some(t.clone()),
                _ => rt.block_on(read_text(p)),
            };
            map(&root, &read, follow, managed.as_deref(), &home)
        })
        .await
        .map_err(|e| crate::ActionError {
            code: "io",
            message: e.to_string(),
        })?;
        let mut v = serde_json::to_value(import).unwrap_or_default();
        v["source"] = source.into();
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Home(tempfile::TempDir);

    impl Home {
        fn new() -> Self {
            Home(tempfile::tempdir().unwrap())
        }
        fn path(&self) -> &Path {
            self.0.path()
        }
        fn write(&self, name: &str, text: &str) -> PathBuf {
            let p = self.path().join(name);
            fs::write(&p, text).unwrap();
            p
        }
        fn map(&self, root: &str, follow: bool, managed: Option<&Path>) -> Import {
            let read = |p: &Path| fs::read_to_string(p).ok();
            map(&self.path().join(root), &read, follow, managed, self.path())
        }
    }

    fn skipped<'a>(i: &'a Import, item: &str) -> Option<&'a str> {
        i.skipped
            .iter()
            .find(|s| s.item == item)
            .map(|s| s.reason.as_str())
    }

    #[test]
    fn git_import_identity_from_root_and_plain_include() {
        let h = Home::new();
        h.write(
            ".gitconfig",
            "[user]\n\tname = Old\n\temail = old@x.io\n[include]\n\tpath = ~/.gitconfig-me\n",
        );
        h.write(
            ".gitconfig-me",
            "[user]\n\tname = Ada\n\temail = ada@x.io\n",
        );
        let i = h.map(".gitconfig", true, None);
        assert_eq!(
            i.identity,
            Some(Identity {
                name: "Ada".into(),
                email: "ada@x.io".into()
            })
        );
        assert_eq!(i.includes_managed, None);
        assert!(i.skipped.is_empty(), "{:?}", i.skipped);
    }

    #[test]
    fn git_import_hasconfig_rule_and_its_scope_forms() {
        let h = Home::new();
        h.write(
            ".gitconfig",
            "[includeIf \"hasconfig:remote.*.url:https://github.com/acme/**\"]\n\tpath = .gitconfig-acme\n\
             [includeIf \"hasconfig:remote.*.url:git@gitlab.com:team/sub/*\"]\n\tpath = ~/.gitconfig-team\n\
             [includeIf \"hasconfig:remote.*.url:https://github.com/*/infra/**\"]\n\tpath = .gitconfig-acme\n\
             [includeIf \"hasconfig:remote.*.url:ssh://git@example.org/x.git\"]\n\tpath = .gitconfig-none\n\
             [includeIf \"gitdir:~/work/\"]\n\tpath = .gitconfig-acme\n",
        );
        h.write(
            ".gitconfig-acme",
            "[user]\nname = Ada\nemail = ada@acme.io\n",
        );
        h.write(
            ".gitconfig-team",
            "[user]\nname = Ada L\nemail = ada@team.io\n",
        );
        h.write(".gitconfig-none", "[core]\neditor = vi\n");
        let i = h.map(".gitconfig", true, None);
        let scopes: Vec<_> = i.rules.iter().map(|r| r.scope.as_str()).collect();
        assert_eq!(scopes, ["github.com/acme", "gitlab.com/team/sub"]);
        assert_eq!(i.rules[0].from, "~/.gitconfig-acme");
        assert_eq!(i.rules[1].email, "ada@team.io");
        assert_eq!(
            skipped(
                &i,
                "includeIf hasconfig:remote.*.url:https://github.com/*/infra/**"
            ),
            Some("scope not expressible")
        );
        assert_eq!(
            skipped(
                &i,
                "includeIf hasconfig:remote.*.url:ssh://git@example.org/x.git"
            ),
            Some("its file sets no user.name and user.email")
        );
        assert_eq!(
            skipped(&i, "includeIf gitdir:~/work/"),
            Some("gitdir rules do not match worktree paths")
        );
        assert_eq!(i.identity, None);
    }

    #[test]
    fn git_import_scope_forms() {
        for (p, s) in [
            ("https://github.com/acme/**", Some("github.com/acme")),
            ("https://github.com/acme/*", Some("github.com/acme")),
            ("git@github.com:acme/app.git", Some("github.com/acme/app")),
            ("ssh://git@host.io:22/acme/", Some("host.io:22/acme")),
            ("https://github.com/**", Some("github.com")),
            ("https://*.example.com/x/**", None),
            ("**", None),
        ] {
            assert_eq!(scope_of(p).as_deref(), s, "{p}");
        }
    }

    #[test]
    fn git_import_helpers_ca_and_rewrites() {
        let h = Home::new();
        let ca = h.write("ca.pem", "-----BEGIN CERTIFICATE-----\n");
        h.write(
            ".gitconfig",
            "[credential \"https://github.com\"]\n\thelper =\n\thelper = !/opt/bin/gh auth git-credential\n\
             [credential \"https://gitlab.example.com\"]\n\thelper = !glab auth git-credential\n\tusername = ada\n\
             [credential \"https://bitbucket.org\"]\n\thelper = osxkeychain\n\
             [credential]\n\thelper = store\n\
             [http \"https://gitlab.example.com/\"]\n\tsslCAInfo = ~/ca.pem\n\
             [http \"https://other.io/\"]\n\tsslCAInfo = ~/missing.pem\n\
             [url \"https://github.com/\"]\n\tinsteadOf = git@github.com:\n\
             [url \"git@gitlab.example.com:\"]\n\tinsteadOf = https://gitlab.example.com/\n\
             [url \"https://mirror.io/\"]\n\tinsteadOf = https://github.com/\n",
        );
        let i = h.map(".gitconfig", true, None);
        let gh = &i.hosts[0].host;
        assert_eq!(gh.host, "github.com");
        assert_eq!(gh.credential, Credential::Provider);
        assert_eq!(gh.provider.as_deref(), Some("github"));
        assert!(gh.prefer_https && !gh.prefer_ssh);
        let gl = &i.hosts[1].host;
        assert_eq!(gl.provider.as_deref(), Some("gitlab"));
        assert_eq!(gl.username.as_deref(), Some("ada"));
        assert_eq!(gl.ca_file.as_deref(), Some(ca.to_str().unwrap()));
        assert!(gl.prefer_ssh && !gl.prefer_https);
        let bb = &i.hosts[2].host;
        assert_eq!(
            (bb.host.as_str(), bb.credential),
            ("bitbucket.org", Credential::None)
        );
        assert_eq!(i.hosts.len(), 3);
        assert_eq!(i.hosts[0].from, "~/.gitconfig");
        assert_eq!(
            skipped(&i, "credential \"https://bitbucket.org\".helper"),
            Some("helper osxkeychain is not available to agents")
        );
        assert_eq!(
            skipped(&i, "credential.helper"),
            Some("helper store is not available to agents")
        );
        assert_eq!(
            skipped(&i, "http \"https://other.io/\".sslCAInfo"),
            Some("file not found")
        );
        assert!(skipped(&i, "url \"https://mirror.io/\".insteadOf").is_some());
        let json = serde_json::to_value(&i).unwrap();
        assert_eq!(json["hosts"][0]["provider"], "github");
        assert_eq!(json["hosts"][0]["preferHttps"], true);
        assert_eq!(json["hosts"][0]["from"], "~/.gitconfig");
    }

    #[test]
    fn git_import_skips_credentials_and_never_returns_them() {
        let h = Home::new();
        h.write(
            ".gitconfig",
            "[url \"https://ada:s3cr3t@github.com/\"]\n\tinsteadOf = https://github.com/\n\
             [remote]\n\tpushDefault = https://bob:hunter2@gitlab.com/x\n\
             [user]\nname = Ada\nemail = ada@x.io\nsigningkey = ABC\n[commit]\ngpgsign\n\
             [alias]\nco = checkout\nst = status\n",
        );
        let i = h.map(".gitconfig", true, None);
        let text = serde_json::to_string(&i).unwrap();
        assert!(
            !text.contains("s3cr3t") && !text.contains("hunter2"),
            "{text}"
        );
        assert_eq!(skipped(&i, "url.insteadof"), Some("holds a credential"));
        assert_eq!(
            skipped(&i, "remote.pushdefault"),
            Some("holds a credential")
        );
        assert!(i.hosts.is_empty());
        assert_eq!(
            skipped(&i, "commit signing"),
            Some("commit signing is never imported")
        );
        assert_eq!(i.skipped.iter().filter(|s| s.item == "alias.*").count(), 1);
        assert!(i.identity.is_some());
    }

    #[test]
    fn git_import_managed_file_is_noted_not_read() {
        let h = Home::new();
        let managed = h.write("xherd.gitconfig", "[user]\nname = Agent\nemail = a@x.io\n");
        h.write(".gitconfig", "[include]\n\tpath = ~/xherd.gitconfig\n");
        let i = h.map(".gitconfig", true, Some(&managed));
        assert_eq!(i.includes_managed, Some(true));
        assert_eq!(i.identity, None);
        h.write(".gitconfig", "[user]\nname = Ada\n");
        let i = h.map(".gitconfig", true, Some(&managed));
        assert_eq!(i.includes_managed, Some(false));
        assert_eq!(
            skipped(&i, "user"),
            Some("needs both user.name and user.email")
        );
    }

    #[test]
    fn git_import_does_not_follow_when_told_not_to() {
        let h = Home::new();
        h.write(
            ".gitconfig",
            "[include]\n\tpath = ~/.gitconfig-me\n\
             [includeIf \"hasconfig:remote.*.url:https://github.com/acme/**\"]\n\tpath = ~/.gitconfig-me\n",
        );
        h.write(".gitconfig-me", "[user]\nname = Ada\nemail = ada@x.io\n");
        let i = h.map(".gitconfig", false, None);
        assert_eq!(i.identity, None);
        assert!(i.rules.is_empty());
        assert_eq!(i.includes_managed, None);
        assert!(skipped(&i, "include ~/.gitconfig-me").is_some());
        assert!(
            skipped(
                &i,
                "includeIf hasconfig:remote.*.url:https://github.com/acme/**"
            )
            .is_some()
        );
    }

    #[test]
    fn git_import_cycles_large_and_broken_files() {
        let h = Home::new();
        h.write(
            ".gitconfig",
            "[include]\n\tpath = a\n\tpath = big\n\tpath = broken\n\tpath = gone\n",
        );
        h.write(
            "a",
            "[include]\n\tpath = ~/.gitconfig\n[user]\nname = A\nemail = a@x.io\n",
        );
        h.write("big", &format!("# {}\n", "x".repeat(MAX_FILE)));
        h.write("broken", "[user]\nname = A\n= nope\n");
        let i = h.map(".gitconfig", true, None);
        assert_eq!(i.identity.as_ref().map(|i| i.name.as_str()), Some("A"));
        assert_eq!(skipped(&i, "~/big"), Some("larger than 64 KiB"));
        assert!(
            skipped(&i, "~/broken")
                .unwrap()
                .starts_with("not readable: line 3")
        );
        assert_eq!(skipped(&i, "~/gone"), Some("file not found"));
        assert_eq!(i.skipped.len(), 3, "{:?}", i.skipped);
    }

    #[test]
    fn git_import_credential_detection() {
        assert!(holds_credential("https://u:p@h/x"));
        assert!(holds_credential("x ssh://a:b@h"));
        assert!(!holds_credential("https://u@h/x"));
        assert!(!holds_credential("git@github.com:acme/x"));
        assert!(!holds_credential("https://h/a:b@c"));
    }
}
