//! Model providers (R1): a plugin that only says how a connection's values
//! become environment variables, launch arguments and a model name for a
//! runtime. Pure: no I/O, no secrets kept.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manifest::{Kind, Manifest};

static FIELD_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9]{0,31}$").unwrap());
static ENV_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z_][A-Z0-9_]*$").unwrap());
static RUNTIME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").unwrap());
static HEADER_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9-]+$").unwrap());
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([^{}]*)\}").unwrap());

/// One value a connection holds (`data.fields`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Field {
    pub id: String,
    #[serde(default)]
    pub label: String,
    /// Stored only in `secrets.json`, write-only in every output (R3, R4).
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<String>,
    /// A URL: a trailing `/` is trimmed, a loopback host can be replaced, and
    /// any `@` in it (as in a user or password) keeps it out of the arguments.
    #[serde(default)]
    pub url: bool,
}

/// What a provider does for one runtime (`data.runtimes.<runtime>`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeEnv {
    /// Env name → value with `{field}` placeholders.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Env names that get the agent's model, when one is set.
    #[serde(default)]
    pub model_env: Vec<String>,
    /// Launch arguments with `{field}` placeholders; never a secret (R1).
    #[serde(default)]
    pub args: Vec<String>,
    /// Env name → JSON whose keys and strings may hold `{field}` and
    /// `{model}`; other braces stay.
    #[serde(default)]
    pub json_env: BTreeMap<String, Value>,
    /// The model name the runtime is given, holding `{model}`; empty leaves
    /// the name as it is. An entry with one needs a model.
    #[serde(default)]
    pub model: String,
    /// Model suggestions that replace the runtime's own (R9).
    #[serde(default)]
    pub models: Vec<String>,
    /// Shown in the agent form (R9).
    #[serde(default)]
    pub notes: String,
    /// A listed model id in the form this runtime expects, holding `{model}`;
    /// empty leaves the id as it is (R-1520).
    #[serde(default)]
    pub suggest: String,
}

/// How to test a connection and list its models (`data.api`, R-1518): `GET`
/// requests as data, no command.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Api {
    /// Header name → value with `{field}` placeholders, sent with each request.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// URL of a request that only checks the connection; without one the
    /// `models` requests are the test.
    #[serde(default)]
    pub test: Option<String>,
    /// Requests that list models, in order.
    pub models: Vec<ModelSource>,
}

/// One request that lists models, and where the ids are in its answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelSource {
    /// URL with `{field}` placeholders.
    pub url: String,
    /// JSON pointer to the array of entries.
    pub items: String,
    /// The key of each entry that holds the id.
    pub id: String,
}

/// The requests of one connection, filled in. Holds secrets: never log it.
#[derive(Clone, PartialEq)]
pub struct ApiRequests {
    pub headers: Vec<(String, String)>,
    pub test: Option<String>,
    pub models: Vec<ModelSource>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Provider {
    #[serde(default)]
    pub fields: Vec<Field>,
    #[serde(default)]
    pub runtimes: BTreeMap<String, RuntimeEnv>,
    #[serde(default)]
    pub api: Option<Api>,
}

/// What a connection gives one spawn of a runtime.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rendered {
    pub env: Vec<(String, String)>,
    pub args: Vec<String>,
    /// The name to give the runtime in place of the model, if it differs.
    pub model: Option<String>,
}

const MODEL: &str = "{model}";

/// Whether `template` holds `{model}` and no other braces.
fn is_model_template(template: &str) -> bool {
    template.contains(MODEL) && !template.replace(MODEL, "").contains(['{', '}'])
}

/// The authority of `url`, as a range; the whole start when it has no scheme.
fn authority(url: &str) -> std::ops::Range<usize> {
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = url[start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| start + i);
    start..end
}

/// Any `@`, not only one in the authority: a password with an unencoded `/`,
/// `?` or `#` ends the authority early.
fn has_userinfo(url: &str) -> bool {
    url.contains('@')
}

/// `url` with `alias` as its host when the host is exactly `localhost`,
/// `127.0.0.1` or `[::1]` (R6). Scheme, user, port and path stay.
pub fn replace_loopback(url: &str, alias: &str) -> String {
    if !url.contains("://") {
        return url.to_string();
    }
    let range = authority(url);
    let auth = &url[range.clone()];
    let host_at = auth.rfind('@').map_or(0, |i| i + 1);
    let rest = &auth[host_at..];
    let len = if rest.starts_with('[') {
        rest.find(']').map_or(rest.len(), |i| i + 1)
    } else {
        rest.find(':').unwrap_or(rest.len())
    };
    if !matches!(&rest[..len], "localhost" | "127.0.0.1" | "[::1]") {
        return url.to_string();
    }
    let from = range.start + host_at;
    format!("{}{alias}{}", &url[..from], &url[from + len..])
}

/// `value` with `replace` applied to every string and key in it.
fn map_strings(value: &Value, replace: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(s) => Value::String(replace(s)),
        Value::Array(a) => Value::Array(a.iter().map(|v| map_strings(v, replace)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (replace(k), map_strings(v, replace)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn uses_model(value: &Value) -> bool {
    match value {
        Value::String(s) => s.contains(MODEL),
        Value::Array(a) => a.iter().any(uses_model),
        Value::Object(o) => o.iter().any(|(k, v)| k.contains(MODEL) || uses_model(v)),
        _ => false,
    }
}

fn check_env_name(name: &str) -> Result<(), String> {
    if !ENV_NAME.is_match(name) {
        return Err(format!(
            "env name {name:?} must match {}",
            ENV_NAME.as_str()
        ));
    }
    if name.starts_with("XHERD_") || name == "PATH" || name == "HOME" {
        return Err(format!("env name {name:?} is reserved"));
    }
    Ok(())
}

impl Provider {
    /// Parse and check `data` of a `provider` manifest.
    pub fn of(m: &Manifest) -> Result<Provider, String> {
        if m.kind != Kind::Provider {
            return Err(format!("{} is not a provider", m.name));
        }
        let p: Provider = serde_json::from_value(Value::Object(m.data.clone()))
            .map_err(|e| format!("data: {e}"))?;
        p.validate()?;
        Ok(p)
    }

    fn validate(&self) -> Result<(), String> {
        let mut ids = BTreeSet::new();
        for f in &self.fields {
            if !FIELD_ID.is_match(&f.id) {
                return Err(format!("field {:?} must match {}", f.id, FIELD_ID.as_str()));
            }
            if !ids.insert(f.id.as_str()) {
                return Err(format!("field {:?} is declared twice", f.id));
            }
            if f.secret && f.default.is_some() {
                return Err(format!("secret field {:?} cannot have a default", f.id));
            }
        }
        if self.runtimes.is_empty() {
            return Err("data.runtimes is empty: a provider supports at least one runtime".into());
        }
        for (runtime, r) in &self.runtimes {
            if !RUNTIME.is_match(runtime) {
                return Err(format!("runtime name {runtime:?} is not valid"));
            }
            let at = |e: String| format!("runtimes.{runtime}: {e}");
            let template = |name: &str, value: &str| self.check_template(name, value).map_err(at);
            for (name, value) in &r.env {
                check_env_name(name).map_err(at)?;
                template(name, value)?;
            }
            for arg in &r.args {
                template("args", arg)?;
                for cap in PLACEHOLDER.captures_iter(arg) {
                    if self.fields.iter().any(|f| f.secret && f.id == cap[1]) {
                        return Err(at(format!("args: {{{}}} is a secret", &cap[1])));
                    }
                }
            }
            for (name, value) in &r.json_env {
                check_env_name(name).map_err(at)?;
                if r.env.contains_key(name) {
                    return Err(at(format!("{name} is in both env and jsonEnv")));
                }
                if r.model.is_empty() && uses_model(value) {
                    return Err(at(format!("{name}: {MODEL} needs a model template")));
                }
            }
            for (name, value) in [("model", &r.model), ("suggest", &r.suggest)] {
                if !value.is_empty() && !is_model_template(value) {
                    return Err(at(format!("{name} must hold {MODEL} and no other braces")));
                }
            }
            for name in &r.model_env {
                check_env_name(name).map_err(at)?;
                if r.env.contains_key(name) || r.json_env.contains_key(name) {
                    return Err(at(format!("{name} is in both env and modelEnv")));
                }
            }
        }
        match &self.api {
            Some(api) => self.check_api(api).map_err(|e| format!("api: {e}")),
            None => Ok(()),
        }
    }

    /// `value` names only declared fields, with balanced braces.
    fn check_template(&self, name: &str, value: &str) -> Result<(), String> {
        for cap in PLACEHOLDER.captures_iter(value) {
            if self.field(&cap[1]).is_none() {
                return Err(format!("{name}: unknown placeholder {{{}}}", &cap[1]));
            }
        }
        if PLACEHOLDER.replace_all(value, "").contains(['{', '}']) {
            return Err(format!("{name}: unbalanced brace"));
        }
        Ok(())
    }

    /// R-1521: a secret goes only in a header, and only to an HTTP URL.
    fn check_api(&self, api: &Api) -> Result<(), String> {
        for (name, value) in &api.headers {
            if !HEADER_NAME.is_match(name) {
                return Err(format!("header name {name:?} is not valid"));
            }
            self.check_template(name, value)?;
        }
        if api.models.is_empty() {
            return Err("models is empty".into());
        }
        for source in &api.models {
            if !(source.items.is_empty() || source.items.starts_with('/')) {
                return Err("items must be a JSON pointer".into());
            }
            if source.id.is_empty() {
                return Err("id is empty".into());
            }
        }
        for url in api.models.iter().map(|m| &m.url).chain(&api.test) {
            self.check_template("url", url)?;
            let from_field = PLACEHOLDER.captures(url).is_some_and(|c| {
                c.get(0).is_some_and(|m| m.start() == 0) && self.field(&c[1]).is_some_and(|f| f.url)
            });
            if !(from_field || url.starts_with("https://") || url.starts_with("http://")) {
                return Err(
                    "a url starts with https://, http:// or the {field} of a url field".into(),
                );
            }
            for cap in PLACEHOLDER.captures_iter(url) {
                if self.field(&cap[1]).is_some_and(|f| f.secret) {
                    return Err(format!("url: {{{}}} is a secret", &cap[1]));
                }
            }
        }
        Ok(())
    }

    fn field(&self, id: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.id == id)
    }

    /// The value a placeholder gets: the connection's, else the field's default.
    /// A URL field loses a trailing `/`, and `host_alias` replaces a loopback
    /// host in it (R6).
    fn value_of(
        &self,
        values: &BTreeMap<String, String>,
        host_alias: Option<&str>,
        id: &str,
    ) -> String {
        let value = values
            .get(id)
            .filter(|v| !v.is_empty())
            .or_else(|| self.field(id).and_then(|f| f.default.as_ref()))
            .cloned()
            .unwrap_or_default();
        if !self.field(id).is_some_and(|f| f.url) {
            return value;
        }
        let value = value.trim_end_matches('/');
        match host_alias {
            Some(alias) => replace_loopback(value, alias),
            None => value.to_string(),
        }
    }

    /// The requests that test a connection and list its models (R-1518), or
    /// `None` when the provider declares none. The error never contains a value.
    pub fn api_requests(
        &self,
        values: &BTreeMap<String, String>,
        host_alias: Option<&str>,
    ) -> Result<Option<ApiRequests>, String> {
        if let Some(id) = self.missing(values).first() {
            return Err(format!("required value {id:?} is missing"));
        }
        let Some(api) = &self.api else {
            return Ok(None);
        };
        let fill = |template: &str| {
            PLACEHOLDER
                .replace_all(template, |c: &regex::Captures| {
                    self.value_of(values, host_alias, &c[1])
                })
                .into_owned()
        };
        let url = |template: &str| {
            for cap in PLACEHOLDER.captures_iter(template) {
                let id = &cap[1];
                if self.field(id).is_some_and(|f| f.url) {
                    continue;
                }
                // Anything else, such as a region, must not change the host.
                let value = self.value_of(values, host_alias, id);
                if value.is_empty() || !value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                {
                    return Err(format!(
                        "value {id:?} cannot go into a URL: letters, digits and - only"
                    ));
                }
            }
            Ok(fill(template))
        };
        let mut headers = Vec::new();
        for (name, template) in &api.headers {
            let value = fill(template);
            if value.contains(char::is_control) {
                return Err(format!(
                    "header {name}: a value contains a control character"
                ));
            }
            headers.push((name.clone(), value));
        }
        let mut models = Vec::new();
        for source in &api.models {
            models.push(ModelSource {
                url: url(&source.url)?,
                ..source.clone()
            });
        }
        Ok(Some(ApiRequests {
            headers,
            test: api.test.as_deref().map(url).transpose()?,
            models,
        }))
    }

    /// A listed `id` as `runtime` expects it (R-1520), or `None` when that is
    /// not a valid model name (R-1521): the answer is untrusted.
    pub fn suggested(&self, runtime: Option<&str>, id: &str) -> Option<String> {
        if id.is_empty() {
            return None;
        }
        let suggest = runtime
            .and_then(|r| self.runtimes.get(r))
            .map_or("", |r| r.suggest.as_str());
        let name = if suggest.is_empty() {
            id.to_string()
        } else {
            suggest.replace(MODEL, id)
        };
        xherd_core::model::clean(&name).ok().flatten()
    }

    /// Whether the provider has an entry for `runtime` (R1).
    pub fn supports(&self, runtime: &str) -> bool {
        self.runtimes.contains_key(runtime)
    }

    pub fn models(&self, runtime: &str) -> &[String] {
        self.runtimes
            .get(runtime)
            .map_or(&[], |r| r.models.as_slice())
    }

    pub fn notes(&self, runtime: &str) -> &str {
        self.runtimes.get(runtime).map_or("", |r| r.notes.as_str())
    }

    /// The fields a connection must still fill: required, no default, no value.
    pub fn missing(&self, values: &BTreeMap<String, String>) -> Vec<&str> {
        self.fields
            .iter()
            .filter(|f| {
                f.required && f.default.is_none() && values.get(&f.id).is_none_or(|v| v.is_empty())
            })
            .map(|f| f.id.as_str())
            .collect()
    }

    /// Whether `runtime` cannot be launched without a model.
    pub fn needs_model(&self, runtime: &str) -> bool {
        self.runtimes
            .get(runtime)
            .is_some_and(|r| !r.model.is_empty())
    }

    /// What `runtime` is launched with: `env`, `jsonEnv` and `args` with
    /// placeholders filled from `values` (a field's default when it has none),
    /// `model` under each `modelEnv` name when set, and the model's name.
    /// `host_alias` replaces a loopback host in URL fields (R6). The error
    /// never contains a value.
    pub fn render(
        &self,
        runtime: &str,
        values: &BTreeMap<String, String>,
        model: Option<&str>,
        host_alias: Option<&str>,
    ) -> Result<Rendered, String> {
        let r = self
            .runtimes
            .get(runtime)
            .ok_or_else(|| format!("no entry for runtime {runtime}"))?;
        if let Some(id) = self.missing(values).first() {
            return Err(format!("required value {id:?} is missing"));
        }
        let model = model.filter(|m| !m.is_empty());
        if model.is_none() && !r.model.is_empty() {
            return Err("a model is required".into());
        }
        let value_of = |id: &str| self.value_of(values, host_alias, id);
        let fill = |template: &str| {
            PLACEHOLDER
                .replace_all(template, |c: &regex::Captures| value_of(&c[1]))
                .into_owned()
        };
        let mut out = Rendered::default();
        for (name, template) in &r.env {
            out.env.push((name.clone(), fill(template)));
        }
        for (name, template) in &r.json_env {
            // One pass, so a value that holds braces is not expanded again.
            let json = map_strings(template, &|s| {
                PLACEHOLDER
                    .replace_all(s, |c: &regex::Captures| match model {
                        Some(model) if &c[0] == MODEL => model.to_string(),
                        _ if self.field(&c[1]).is_some() => value_of(&c[1]),
                        _ => c[0].to_string(),
                    })
                    .into_owned()
            });
            // JSON writes a NUL as `\u0000`, so look before serializing.
            let nul = std::cell::Cell::new(false);
            map_strings(&json, &|s| {
                nul.set(nul.get() || s.contains('\0'));
                String::new()
            });
            if nul.get() {
                return Err(format!("{name}: a value contains a NUL byte"));
            }
            out.env.push((name.clone(), json.to_string()));
        }
        if let Some((name, _)) = out.env.iter().find(|(_, v)| v.contains('\0')) {
            return Err(format!("{name}: a value contains a NUL byte"));
        }
        for template in &r.args {
            for cap in PLACEHOLDER.captures_iter(template) {
                let id = &cap[1];
                let value = value_of(id);
                if value.contains(|c: char| c == '"' || c == '\\' || c.is_control()) {
                    return Err(format!(
                        "value {id:?} cannot go into an argument: it has a quote, a backslash or a control character"
                    ));
                }
                if self.field(id).is_some_and(|f| f.url) && has_userinfo(&value) {
                    return Err(format!(
                        "value {id:?} cannot go into an argument: the URL has an @ (a user or password)"
                    ));
                }
            }
            out.args.push(fill(template));
        }
        if let Some(model) = model {
            for name in &r.model_env {
                out.env.push((name.clone(), model.to_string()));
            }
            if !r.model.is_empty() {
                out.model = Some(r.model.replace(MODEL, model));
            }
        }
        Ok(out)
    }
}

/// The ids in the answer to a `source` request, or `None` when its `items`
/// is not an array. An entry without a text id is left out.
pub fn model_ids(body: &Value, source: &ModelSource) -> Option<Vec<String>> {
    let items = body.pointer(&source.items)?.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| item.get(&source.id)?.as_str().map(str::to_string))
            .collect(),
    )
}

/// `NAME='value'` lines for a launcher to source with `set -a; .`. Single
/// quotes, with `'` written as `'\''`: no value can run or expand anything.
pub fn env_file_text(env: &[(String, String)]) -> String {
    let mut text = String::new();
    for (name, value) in env {
        text.push_str(name);
        text.push_str("='");
        text.push_str(&value.replace('\'', r"'\''"));
        text.push_str("'\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(data: &str) -> Result<Manifest, String> {
        Manifest::parse(&format!(
            r#"{{"name": "acme", "kind": "provider", "version": "0.1.0", "data": {data}}}"#
        ))
    }

    const GOOD: &str = r#"{
        "fields": [
            {"id": "apiKey", "label": "API key", "secret": true, "required": true},
            {"id": "baseUrl", "default": "https://llm.example/api"}
        ],
        "runtimes": {
            "claude-code": {
                "env": {"ANTHROPIC_BASE_URL": "{baseUrl}", "ANTHROPIC_AUTH_TOKEN": "{apiKey}", "ANTHROPIC_API_KEY": ""},
                "modelEnv": ["ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_OPUS_MODEL"],
                "models": ["a/b"],
                "notes": "Needs tool use."
            }
        }
    }"#;

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn provider(data: &str) -> Provider {
        Provider::of(&manifest(data).unwrap()).unwrap()
    }

    #[test]
    fn a_valid_provider_parses_and_supports_only_its_runtimes() {
        let p = provider(GOOD);
        assert!(p.supports("claude-code"));
        assert!(!p.supports("opencode"));
        assert_eq!(p.models("claude-code"), ["a/b"]);
        assert_eq!(p.notes("claude-code"), "Needs tool use.");
        assert_eq!(p.notes("opencode"), "");
    }

    #[test]
    fn manifests_with_unknown_keys_or_no_runtime_are_refused() {
        let bad = |data: &str| manifest(data).unwrap_err();
        assert!(bad(r#"{"runtimes": {"claude-code": {"env": {}, "extra": 1}}}"#).contains("extra"));
        assert!(bad(r#"{"runtimes": {"claude-code": {}}, "other": 1}"#).contains("other"));
        assert!(
            bad(r#"{"fields": [{"id": "a", "oops": true}], "runtimes": {"x": {}}}"#)
                .contains("oops")
        );
        assert!(bad(r#"{"fields": []}"#).contains("at least one runtime"));
        assert!(bad(r#"{"runtimes": {"Bad Runtime": {}}}"#).contains("runtime name"));
    }

    #[test]
    fn bad_placeholders_and_fields_are_refused() {
        let with = |env: &str| {
            manifest(&format!(
                r#"{{"fields": [{{"id": "k"}}], "runtimes": {{"x": {{"env": {{"A": "{env}"}}}}}}}}"#
            ))
        };
        assert!(with("{k}").is_ok());
        assert!(with("{nope}").unwrap_err().contains("unknown placeholder"));
        assert!(with("{k").unwrap_err().contains("unbalanced"));
        assert!(with("k}").unwrap_err().contains("unbalanced"));
        assert!(
            manifest(r#"{"fields": [{"id": "k"}, {"id": "k"}], "runtimes": {"x": {}}}"#)
                .unwrap_err()
                .contains("twice")
        );
        assert!(
            manifest(r#"{"fields": [{"id": "k", "secret": true, "default": "v"}], "runtimes": {"x": {}}}"#)
                .unwrap_err()
                .contains("secret")
        );
    }

    #[test]
    fn forbidden_env_names_are_refused() {
        for name in ["XHERD_JOB_TOKEN", "PATH", "HOME", "lower", "1A", "A-B"] {
            let e = manifest(&format!(
                r#"{{"runtimes": {{"x": {{"env": {{"{name}": "v"}}}}}}}}"#
            ))
            .unwrap_err();
            assert!(e.contains("env name"), "{name}: {e}");
            let e = manifest(&format!(
                r#"{{"runtimes": {{"x": {{"modelEnv": ["{name}"]}}}}}}"#
            ))
            .unwrap_err();
            assert!(e.contains("env name"), "{name}: {e}");
        }
        let e =
            manifest(r#"{"runtimes": {"x": {"env": {"M": "v"}, "modelEnv": ["M"]}}}"#).unwrap_err();
        assert!(e.contains("both"));
    }

    #[test]
    fn render_env_fills_placeholders_defaults_and_the_model() {
        let p = provider(GOOD);
        let v = values(&[("apiKey", "sk-1")]);
        let env = p.render("claude-code", &v, None, None).unwrap().env;
        assert_eq!(
            env,
            [
                ("ANTHROPIC_API_KEY".into(), "".into()),
                ("ANTHROPIC_AUTH_TOKEN".into(), "sk-1".into()),
                (
                    "ANTHROPIC_BASE_URL".into(),
                    "https://llm.example/api".into()
                ),
            ]
        );
        let env = p
            .render(
                "claude-code",
                &values(&[("apiKey", "k"), ("baseUrl", "http://h")]),
                Some("m/x"),
                None,
            )
            .unwrap()
            .env;
        assert!(env.contains(&("ANTHROPIC_BASE_URL".into(), "http://h".into())));
        assert!(env.contains(&("ANTHROPIC_DEFAULT_SONNET_MODEL".into(), "m/x".into())));
        assert!(env.contains(&("ANTHROPIC_DEFAULT_OPUS_MODEL".into(), "m/x".into())));
        let none = p.render("claude-code", &v, Some(""), None).unwrap().env;
        assert!(!none.iter().any(|(k, _)| k.ends_with("_MODEL")));
    }

    #[test]
    fn render_env_refuses_a_missing_value_or_runtime_without_echoing_values() {
        let p = provider(GOOD);
        assert_eq!(p.missing(&values(&[])), ["apiKey"]);
        assert!(p.missing(&values(&[("apiKey", "k")])).is_empty());
        let e = p
            .render("claude-code", &values(&[]), None, None)
            .unwrap_err();
        assert!(e.contains("apiKey"));
        let e = p
            .render("opencode", &values(&[("apiKey", "SECRET")]), None, None)
            .unwrap_err();
        assert!(e.contains("opencode") && !e.contains("SECRET"));
        let e = p
            .render(
                "claude-code",
                &values(&[("apiKey", "SECRET\0")]),
                None,
                None,
            )
            .unwrap_err();
        assert!(e.contains("NUL") && !e.contains("SECRET"));
    }

    const FULL: &str = r#"{
        "fields": [
            {"id": "apiKey", "secret": true},
            {"id": "baseUrl", "url": true, "default": "http://localhost:11434/"}
        ],
        "runtimes": {
            "codex": {
                "env": {"LLM_PROVIDER_API_KEY": "{apiKey}"},
                "args": ["-c", "model_providers.x.base_url=\"{baseUrl}/v1\""]
            },
            "opencode": {
                "jsonEnv": {"LLM_PROVIDER_CONFIG": {"x": {
                    "options": {"baseURL": "{baseUrl}", "apiKey": "{env:KEY}", "raw": "{apiKey}"},
                    "models": {"{model}": {}}
                }}},
                "model": "x/{model}"
            }
        }
    }"#;

    #[test]
    fn args_and_json_env_are_rendered() {
        let p = provider(FULL);
        let v = values(&[("apiKey", "sk-1")]);
        let r = p.render("codex", &v, Some("m"), None).unwrap();
        assert_eq!(
            r.args,
            [
                "-c",
                "model_providers.x.base_url=\"http://localhost:11434/v1\""
            ]
        );
        assert_eq!(r.env, [("LLM_PROVIDER_API_KEY".into(), "sk-1".into())]);
        assert_eq!(r.model, None);
        assert!(!p.needs_model("codex"));

        // A value with quotes, braces or placeholders is escaped, not expanded.
        let v = values(&[("apiKey", "a\"b\\{model}")]);
        let r = p
            .render("opencode", &v, Some("q\"/m"), Some("h.internal"))
            .unwrap();
        assert!(p.needs_model("opencode"));
        assert_eq!(r.model.as_deref(), Some("x/q\"/m"));
        let json: Value = serde_json::from_str(&r.env[0].1).unwrap();
        assert_eq!(json["x"]["options"]["baseURL"], "http://h.internal:11434");
        assert_eq!(json["x"]["options"]["apiKey"], "{env:KEY}");
        assert_eq!(json["x"]["options"]["raw"], "a\"b\\{model}");
        assert!(json["x"]["models"]["q\"/m"].is_object());

        let e = p.render("opencode", &v, Some(""), None).unwrap_err();
        assert!(e.contains("model is required"), "{e}");
        let v = values(&[("apiKey", "SECRET\0")]);
        let e = p.render("opencode", &v, Some("m"), None).unwrap_err();
        assert!(e.contains("NUL") && !e.contains("SECRET"), "{e}");
    }

    #[test]
    fn unsafe_argument_values_are_refused_without_echoing_them() {
        let p = provider(FULL);
        for url in [
            "http://SECRET\"x",
            "http://SECRET\\x",
            "http://SECRET\nx",
            "http://SECRET:pw@h/v1",
            "SECRET@h",
            "http://SECRET:pa/ss@h",
            "http://SECRET:pa?ss@h",
            "http://SECRET:pa#ss@h",
            "http://h/SECRET@b",
        ] {
            let v = values(&[("baseUrl", url)]);
            let e = p.render("codex", &v, None, None).unwrap_err();
            assert!(e.contains("baseUrl") && !e.contains("SECRET"), "{e}");
        }
    }

    #[test]
    fn only_a_loopback_host_is_replaced() {
        let to = |url: &str| replace_loopback(url, "alias");
        assert_eq!(to("http://localhost:11434/v1"), "http://alias:11434/v1");
        assert_eq!(to("https://127.0.0.1"), "https://alias");
        assert_eq!(to("http://[::1]:80/a?b"), "http://alias:80/a?b");
        assert_eq!(to("http://u:p@localhost/x"), "http://u:p@alias/x");
        for same in [
            "http://127.0.0.2:1",
            "http://localhost.example",
            "http://example.com/localhost",
            "http://localhost@example.com",
            "localhost:11434",
        ] {
            assert_eq!(to(same), same);
        }
    }

    #[test]
    fn manifests_with_bad_args_json_env_or_model_are_refused() {
        let bad = |entry: &str| {
            manifest(&format!(
                r#"{{"fields": [{{"id": "k", "secret": true}}], "runtimes": {{"x": {entry}}}}}"#
            ))
            .unwrap_err()
        };
        assert!(bad(r#"{"args": ["--key={k}"]}"#).contains("secret"));
        assert!(bad(r#"{"args": ["{nope}"]}"#).contains("unknown placeholder"));
        assert!(bad(r#"{"jsonEnv": {"PATH": {}}}"#).contains("reserved"));
        assert!(bad(r#"{"env": {"A": ""}, "jsonEnv": {"A": {}}}"#).contains("both"));
        assert!(bad(r#"{"modelEnv": ["A"], "jsonEnv": {"A": {}}}"#).contains("both"));
        assert!(bad(r#"{"jsonEnv": {"A": {"{model}": 1}}}"#).contains("model template"));
        assert!(bad(r#"{"model": "x"}"#).contains("must hold"));
        assert!(bad(r#"{"model": "{k}/{model}"}"#).contains("must hold"));
    }

    const API: &str = r#"{
        "fields": [
            {"id": "apiKey", "secret": true, "required": true},
            {"id": "baseUrl", "url": true, "default": "http://localhost:4000/"},
            {"id": "region"}
        ],
        "runtimes": {"opencode": {"suggest": "acme/{model}"}, "codex": {}},
        "api": {
            "headers": {"Authorization": "Bearer {apiKey}"},
            "test": "{baseUrl}/v1/key",
            "models": [
                {"url": "{baseUrl}/v1/models", "items": "/data", "id": "id"},
                {"url": "https://x.{region}.example/m", "items": "", "id": "name"}
            ]
        }
    }"#;

    #[test]
    fn api_requests_are_filled_from_the_connection() {
        let p = provider(API);
        let v = values(&[("apiKey", "sk-1"), ("region", "eu-1")]);
        let r = p.api_requests(&v, Some("h.internal")).unwrap().unwrap();
        assert_eq!(r.headers, [("Authorization".into(), "Bearer sk-1".into())]);
        assert_eq!(r.test.as_deref(), Some("http://h.internal:4000/v1/key"));
        let urls: Vec<&str> = r.models.iter().map(|m| m.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "http://h.internal:4000/v1/models",
                "https://x.eu-1.example/m"
            ]
        );
        assert!(
            provider(GOOD)
                .api_requests(&v, None)
                .is_ok_and(|r| r.is_none())
        );
        // A missing value is reported even when there is nothing to request.
        let e = provider(GOOD).api_requests(&values(&[]), None).err();
        assert!(e.is_some_and(|e| e.contains("apiKey")));
    }

    #[test]
    fn api_requests_refuse_bad_values_without_echoing_them() {
        let p = provider(API);
        for (key, region) in [
            ("SECRET\nx", "eu"),
            ("SECRET", ""),
            ("SECRET", "SECRET.evil.test/"),
            ("SECRET", "a@SECRET"),
            ("", "eu"),
        ] {
            let v = values(&[("apiKey", key), ("region", region)]);
            let e = p.api_requests(&v, None).err().unwrap();
            assert!(!e.contains("SECRET"), "{e}");
        }
    }

    #[test]
    fn bad_api_declarations_and_suggest_are_refused() {
        let bad = |runtime: &str, api: &str| {
            manifest(&format!(
                r#"{{"fields": [{{"id": "k", "secret": true}}, {{"id": "u", "url": true}}, {{"id": "r"}}],
                    "runtimes": {{"x": {runtime}}}, "api": {api}}}"#
            ))
            .unwrap_err()
        };
        let source = |url: &str, items: &str, id: &str| {
            format!(r#"{{"models": [{{"url": "{url}", "items": "{items}", "id": "{id}"}}]}}"#)
        };
        let url = |url: &str| bad("{}", &source(url, "", "id"));
        assert!(url("ftp://h").contains("starts with"));
        assert!(url("{r}/v1").contains("starts with"));
        assert!(url("x{u}/v1").contains("starts with"));
        assert!(url("https://h/{k}").contains("secret"));
        assert!(url("https://h/{nope}").contains("unknown placeholder"));
        assert!(url("https://h/{r").contains("unbalanced"));
        assert!(bad("{}", r#"{"models": []}"#).contains("empty"));
        assert!(bad("{}", &source("{u}", "data", "id")).contains("pointer"));
        assert!(bad("{}", &source("{u}", "", "")).contains("id is empty"));
        let good = source("{u}", "", "id");
        assert!(bad(r#"{"suggest": "x"}"#, &good).contains("suggest must hold"));
        assert!(bad(r#"{"suggest": "{k}/{model}"}"#, &good).contains("suggest must hold"));
        let headers = r#"{"headers": {"A B": ""}, "models": []}"#;
        assert!(bad("{}", headers).contains("header name"));
        let test = r#"{"test": "ftp://h", "models": [{"url": "{u}", "items": "", "id": "id"}]}"#;
        assert!(bad("{}", test).contains("starts with"));
    }

    #[test]
    fn listed_ids_are_read_and_invalid_names_dropped() {
        let p = provider(API);
        let source = ModelSource {
            url: String::new(),
            items: "/data".into(),
            id: "id".into(),
        };
        let body = serde_json::json!({"data": [{"id": "a/b"}, {"id": 1}, {}, {"id": "no good"}]});
        assert_eq!(model_ids(&body, &source).unwrap(), ["a/b", "no good"]);
        assert_eq!(model_ids(&serde_json::json!({"data": {}}), &source), None);
        assert_eq!(model_ids(&serde_json::json!({}), &source), None);

        assert_eq!(
            p.suggested(Some("opencode"), "a/b").as_deref(),
            Some("acme/a/b")
        );
        assert_eq!(p.suggested(Some("codex"), "a/b").as_deref(), Some("a/b"));
        assert_eq!(p.suggested(None, "a/b").as_deref(), Some("a/b"));
        for bad in ["", "no good", "-x", "$(id)"] {
            assert_eq!(p.suggested(None, bad), None, "{bad}");
        }
        assert_eq!(p.suggested(Some("opencode"), ""), None);
    }

    #[test]
    fn the_env_file_reads_back_literally_through_sh() {
        let nasty = [
            "it's",
            "$(touch pwned)",
            "`id`",
            "a\"b $HOME \\n",
            "two\nlines",
            "",
        ];
        let env: Vec<(String, String)> = nasty
            .iter()
            .enumerate()
            .map(|(i, v)| (format!("V{i}"), v.to_string()))
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.env");
        std::fs::write(&file, env_file_text(&env)).unwrap();
        for (name, want) in &env {
            let out = std::process::Command::new("sh")
                .current_dir(dir.path())
                .args(["-c", r#"set -a; . "$1"; shift; exec printenv "$@""#, "x"])
                .arg(&file)
                .arg(name)
                .output()
                .unwrap();
            let got = String::from_utf8(out.stdout).unwrap();
            assert_eq!(got, format!("{want}\n"), "{name}");
        }
        assert!(!dir.path().join("pwned").exists());
    }
}
