//! Testing a saved provider connection and listing its models (R-1519..R-1521):
//! the `GET` requests its plugin declares, sent with the connection's values.
//! Nothing is saved. An error from the request or the answer body is never
//! shown: every message here is xherd's own text.

use std::collections::BTreeSet;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use xherd_plugin::provider::{ApiRequests, Provider, model_ids};

use crate::{ActionError, Daemon};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY: u64 = 8 * 1024 * 1024;
const MAX_MODELS: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderStatus {
    Ok,
    KeyRefused,
    Unreachable,
    Unexpected,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTest {
    pub status: ProviderStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModels {
    pub status: ProviderStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    pub models: Vec<String>,
    /// Ids left out: not a valid model name, or over the limit.
    pub dropped: usize,
    pub message: String,
}

/// Why a request gave no usable answer.
type Failure = (ProviderStatus, Option<u16>);

fn message(status: ProviderStatus, http: Option<u16>) -> String {
    let text = match status {
        ProviderStatus::Ok => "the connection works",
        ProviderStatus::KeyRefused => "the provider refused the key",
        ProviderStatus::Unreachable => "the provider could not be reached",
        ProviderStatus::Unexpected => "the provider gave an unexpected answer",
        ProviderStatus::Unsupported => "this provider cannot be tested",
    };
    match http {
        Some(code) => format!("{text} (HTTP {code})"),
        None => text.into(),
    }
}

fn test_of((status, http_status): Failure) -> ProviderTest {
    ProviderTest {
        status,
        http_status,
        message: message(status, http_status),
    }
}

/// One `GET`, no redirects: the status and, for a 2xx, the body as JSON
/// (`None` when it is not JSON or is too large).
fn get(url: &str, headers: &[(String, String)]) -> Result<(u16, Option<Value>), Failure> {
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .timeout_global(Some(TIMEOUT))
        .build()
        .new_agent();
    let mut request = agent.get(url);
    for (name, value) in headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let mut response = request
        .call()
        .map_err(|_| (ProviderStatus::Unreachable, None))?;
    let code = response.status().as_u16();
    match code {
        401 | 403 => Err((ProviderStatus::KeyRefused, Some(code))),
        200..=299 => {
            let body = response.body_mut().with_config().limit(MAX_BODY);
            let json = body.read_to_vec().ok();
            Ok((code, json.and_then(|b| serde_json::from_slice(&b).ok())))
        }
        _ => Ok((code, None)),
    }
}

/// The ids of every `models` request, merged in order. A 404, or a 2xx answer
/// without the list, skips that request; it is a failure when none has one.
/// With `first_only`, nothing is sent after the first list.
fn list(requests: &ApiRequests, first_only: bool) -> Result<Vec<String>, Failure> {
    let mut ids = Vec::new();
    let mut listed = false;
    let mut last = None;
    for source in &requests.models {
        let (code, body) = get(&source.url, &requests.headers)?;
        last = Some(code);
        if !matches!(code, 200..=299 | 404) {
            return Err((ProviderStatus::Unexpected, last));
        }
        if let Some(found) = body.and_then(|b| model_ids(&b, source)) {
            listed = true;
            ids.extend(found);
            if first_only {
                break;
            }
        }
    }
    if listed {
        Ok(ids)
    } else {
        Err((ProviderStatus::Unexpected, last))
    }
}

fn run_test(requests: &ApiRequests) -> ProviderTest {
    let result = match &requests.test {
        Some(url) => get(url, &requests.headers).and_then(|(code, body)| {
            if body.is_some_and(|b| b.is_object()) {
                Ok(())
            } else {
                Err((ProviderStatus::Unexpected, Some(code)))
            }
        }),
        None => list(requests, true).map(|_| ()),
    };
    test_of(result.err().unwrap_or((ProviderStatus::Ok, None)))
}

fn run_models(
    provider: &Provider,
    runtime: Option<&str>,
    requests: &ApiRequests,
) -> ProviderModels {
    let (failure, ids) = match list(requests, false) {
        Ok(ids) => ((ProviderStatus::Ok, None), ids),
        Err(failure) => (failure, Vec::new()),
    };
    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    let mut dropped = 0;
    for id in ids {
        match provider.suggested(runtime, &id) {
            Some(name) if seen.contains(&name) => {}
            Some(name) if models.len() < MAX_MODELS => {
                seen.insert(name.clone());
                models.push(name);
            }
            _ => dropped += 1,
        }
    }
    let test = test_of(failure);
    ProviderModels {
        status: test.status,
        http_status: test.http_status,
        message: test.message,
        models,
        dropped,
    }
}

fn internal(e: tokio::task::JoinError) -> ActionError {
    ActionError {
        code: "io",
        message: e.to_string(),
    }
}

impl Daemon {
    /// Whether connection `name` answers and takes its key, with a request
    /// that sends no prompt (R-1519).
    pub async fn test_provider(&self, name: &str) -> Result<ProviderTest, ActionError> {
        let (_, requests) = self.provider_env().api(name, None).await?;
        let Some(requests) = requests else {
            return Ok(test_of((ProviderStatus::Unsupported, None)));
        };
        tokio::task::spawn_blocking(move || run_test(&requests))
            .await
            .map_err(internal)
    }

    /// The models connection `name` offers, named as `runtime` expects them
    /// (R-1520); without a runtime the ids are as listed.
    pub async fn provider_models(
        &self,
        name: &str,
        runtime: Option<&str>,
    ) -> Result<ProviderModels, ActionError> {
        let (provider, requests) = self.provider_env().api(name, runtime).await?;
        let Some(requests) = requests else {
            let test = test_of((ProviderStatus::Unsupported, None));
            return Ok(ProviderModels {
                status: test.status,
                http_status: None,
                models: Vec::new(),
                dropped: 0,
                message: "this provider cannot list models".into(),
            });
        };
        let runtime = runtime.map(str::to_string);
        tokio::task::spawn_blocking(move || run_models(&provider, runtime.as_deref(), &requests))
            .await
            .map_err(internal)
    }
}
