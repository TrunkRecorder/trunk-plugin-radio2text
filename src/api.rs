//! Radio2Text's API (its docs/intake.md).

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use trunk_recorder_plugin::Multipart;

use crate::audio::Audio;
use crate::sample::Room;

pub struct Api {
    agent: ureq::Agent,
    server: String,
}

/// Why there's no answer to use.
#[derive(Debug)]
pub enum Failure {
    /// 401: it doesn't know the key.
    Key,
    /// Any other status than 200, its `Retry-After`, and what the answer said.
    Status(u16, Option<String>, String),
    /// Not reached, or an answer that isn't Radio2Text's.
    Unreachable(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Key => write!(f, "HTTP 401"),
            Failure::Status(s, _, said) if said.is_empty() => write!(f, "HTTP {s}"),
            Failure::Status(s, _, said) => write!(f, "HTTP {s}: {said}"),
            Failure::Unreachable(e) => write!(f, "{e}"),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairStart {
    pub code: String,
    pub secret: String,
    pub url: String,
    #[serde(default)]
    pub poll_s: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
/// The recorder as Radio2Text knows it. (An answer may have it again as `site`, what it was called before.
/// That isn't read: as an alias it would be a second `instance`, which serde refuses.)
pub struct Instance {
    pub name: String,
    pub status: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum Claim {
    Waiting,
    Paired { key: String, instance: Instance },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quota {
    pub instance: Instance,
    pub cap: u32,
    pub waiting: u32,
    pub slots: u32,
    pub per_talkgroup: u32,
    #[serde(default)]
    pub talkgroups: Vec<Waiting>,
    pub limits: Limits,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub message: String,
    pub poll_s: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Waiting {
    pub system: String,
    pub talkgroup: u32,
    pub waiting: u32,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub min_s: f64,
    pub max_s: f64,
    pub max_bytes: usize,
}

impl Quota {
    pub fn room(&self) -> Room {
        let waiting: BTreeMap<_, _> = self.talkgroups.iter().map(|t| ((t.system.clone(), t.talkgroup), t.waiting)).collect();
        Room { slots: self.slots, per_talkgroup: self.per_talkgroup, waiting }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Answer {
    pub accepted: bool,
    #[serde(default)]
    pub duplicate: bool,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub slots: u32,
}

/// Asking takes less than this: the Connect button waits 15 s for its answer.
const ASK: Duration = Duration::from_secs(6);
/// Sending a clip takes less than this.
pub const SEND: Duration = Duration::from_secs(45);

impl Api {
    pub fn new(server: &str) -> Api {
        let agent = ureq::Agent::config_builder()
            // A 400 comes back to be read, not as an error.
            .http_status_as_error(false)
            // The key and the audio go to the server that's set and to no other, whatever it answers.
            .max_redirects(0)
            .user_agent(concat!("trunk-pro-radio2text/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Api { agent, server: server.to_string() }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/v1{path}", self.server)
    }

    pub fn pair_start(&self, recorder: &str) -> Result<PairStart, Failure> {
        self.post("/pair/start", &json!({ "recorder": recorder }))
    }

    pub fn pair_claim(&self, code: &str, secret: &str) -> Result<Claim, Failure> {
        self.post("/pair/claim", &json!({ "code": code, "secret": secret }))
    }

    fn post<T: DeserializeOwned>(&self, path: &str, body: &Value) -> Result<T, Failure> {
        let r = self.agent.post(self.url(path)).config().timeout_global(Some(ASK)).build();
        answer(r.header("Content-Type", "application/json").send(body.to_string()))
    }

    pub fn quota(&self, key: &str) -> Result<Quota, Failure> {
        let r = self.agent.get(self.url("/instance/quota")).config().timeout_global(Some(ASK)).build();
        answer(r.header("Authorization", bearer(key)).call())
    }

    pub fn clip(&self, key: &str, meta: &Value, audio: &Audio, frames: Option<&[u8]>, within: Duration) -> Result<Answer, Failure> {
        let mut form = Multipart::new().text("meta", meta.to_string()).file("audio", audio.file_name, audio.content_type, &audio.bytes);
        if let Some(f) = frames {
            form = form.file("frames", "frames.jsonl.gz", "application/gzip", f);
        }
        let (body, content_type) = form.finish();
        let r = self.agent.post(self.url("/clips")).config().timeout_global(Some(within)).build();
        answer(r.header("Authorization", bearer(key)).header("Content-Type", content_type).send(&body))
    }
}

/// A `Retry-After`'s seconds, an hour at most. (The SDK panics on more than a `Duration` holds; a date is no wait.)
pub fn wait_of(retry_after: &str) -> Option<String> {
    let s = retry_after.trim().parse::<f64>().ok().filter(|s| s.is_finite() && *s >= 0.0)?;
    Some(s.min(3600.0).to_string())
}

fn bearer(key: &str) -> String {
    format!("Bearer {key}")
}

fn answer<T: DeserializeOwned>(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<T, Failure> {
    let mut r = r.map_err(|e| Failure::Unreachable(e.to_string()))?;
    let status = r.status().as_u16();
    let retry_after = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(wait_of);
    let text = r.body_mut().read_to_string();
    match status {
        200 => serde_json::from_str(&text.map_err(|e| Failure::Unreachable(e.to_string()))?)
            .map_err(|e| Failure::Unreachable(format!("an answer that isn't Radio2Text's ({e})"))),
        401 => Err(Failure::Key),
        _ => {
            let text = text.unwrap_or_default();
            let said = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or(text);
            Err(Failure::Status(status, retry_after, said.trim().chars().take(200).collect()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_the_sdk_can_hold() {
        assert_eq!((wait_of("120"), wait_of(" 1.5 ")), (Some("120".into()), Some("1.5".into())));
        assert_eq!((wait_of("1e30"), wait_of("99999999999999999999999")), (Some("3600".into()), Some("3600".into())));
        for none in ["inf", "NaN", "-1", "", "Fri, 25 Dec 2026 00:00:00 GMT"] {
            assert_eq!(wait_of(none), None, "{none}");
        }
        trunk_recorder_plugin::Attempt::from_status(503, wait_of("1e30").as_deref(), "");
    }
}
