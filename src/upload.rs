//! One call to Radio2Text: `POST /clips`, on one of the queue's threads.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use trunk_recorder_plugin::{Attempt, ConcludedCall, Host};

use crate::api::{Answer, Api, Failure, SEND};
use crate::audio::{audio_of, frames_part};
use crate::engine::{Msg, candidate};
use crate::meta::{Identity, meta};
use crate::sample::{Candidate, TALKGROUP_FULL};
use crate::settings::Conf;

pub const NOT_CONNECTED: &str = "not connected to Radio2Text";
const KEY_REFUSED: &str = "Radio2Text doesn't know the key: connect again";

/// What the uploads go by, kept up to date by the engine.
pub struct Shared {
    pub conf: Arc<Conf>,
    pub api: Arc<Api>,
    pub key: Option<String>,
    /// Why nothing is to be sent for now (the instance is full, or paused).
    pub gate: Option<&'static str>,
    /// The most a clip's file may be, bytes.
    pub max_bytes: usize,
    pub identities: HashMap<u32, Identity>,
    /// The recorder is stopping: uploads are to be over by then.
    pub stop_by: Option<Instant>,
}

/// What an upload came to, for the engine.
pub enum Ended {
    Sent {
        slots: u32,
        call: Candidate,
    },
    Refused {
        answer: Answer,
        system: String,
        talkgroup: u32,
    },
    /// The key it was sent with isn't known.
    BadKey(String),
}

/// The call's voice-frames file, when the recorder made one: a digital call, on a recorder new
/// enough to have them (asked for by `format::FRAMES` in main.rs's manifest; an older one ignores it).
fn frames_file(call: &ConcludedCall) -> Option<&Path> {
    call.files.frames.as_deref()
}

/// Send `call`, and say what became of it.
pub fn upload(call: &ConcludedCall, shared: &Mutex<Shared>, tell: &Sender<Msg>, host: &Host) -> Attempt {
    let (conf, api, key, max_bytes, identity, stop_by) = {
        let s = shared.lock().unwrap();
        if let Some(why) = s.gate {
            return Attempt::Skip(why.into());
        }
        let Some(key) = s.key.clone() else {
            return Attempt::Skip(NOT_CONNECTED.into());
        };
        (s.conf.clone(), s.api.clone(), key, s.max_bytes, s.identities.get(&call.call.system_id).cloned(), s.stop_by)
    };
    // (It was when it was picked. Its system or talkgroup may have been turned off since: while it waited to be
    // tried again, or since the last run.)
    let sys = match conf.allows(&call.call) {
        Ok(s) => s,
        Err(why) => return Attempt::Skip(why.into()),
    };
    // Less time as the recorder stops: what can't be sent in it is sent when it next starts.
    let within = stop_by.map_or(SEND, |by| SEND.min(by.saturating_duration_since(Instant::now())));
    if within < Duration::from_secs(1) {
        return Attempt::Retry("the recorder is stopping".into());
    }
    let wav = match std::fs::read(&call.files.wav) {
        Ok(b) => b,
        Err(e) => {
            host.warn(format!("{}: can't read its audio: {e}", call.path));
            return Attempt::Fail("its audio can't be read".into());
        }
    };
    let audio = audio_of(wav);
    if let Some(why) = &audio.fell_back {
        host.warn(format!("{}: sent as WAV, not FLAC: {why}", call.path));
    }
    if audio.bytes.len() > max_bytes {
        return Attempt::Skip("bigger than Radio2Text takes".into());
    }
    let frames = frames_part(frames_file(call)).filter(|f| f.len() <= max_bytes);
    let meta = meta(&call.call, sys, identity.as_ref(), conf.config.loudness_leveled, &conf.version);
    match api.clip(&key, &meta, &audio, frames.as_deref(), within) {
        Ok(a) if a.accepted => {
            if a.duplicate {
                host.info(format!("{}: Radio2Text has it already", call.path));
            }
            let _ = tell.send(Msg::Ended(Ended::Sent { slots: a.slots, call: candidate(call, sys) }));
            Attempt::Done { url: String::new() }
        }
        // Not wanted, which isn't a failure: skipped.
        Ok(answer) => {
            host.info(format!("{}: not taken: {}", call.path, if answer.message.is_empty() { &answer.reason } else { &answer.message }));
            let why = reason(&answer.reason);
            let _ = tell.send(Msg::Ended(Ended::Refused { answer, system: sys.wire_name.clone(), talkgroup: call.call.talkgroup }));
            Attempt::Skip(why.into())
        }
        Err(Failure::Key) => {
            let _ = tell.send(Msg::Ended(Ended::BadKey(key)));
            Attempt::Fail(KEY_REFUSED.into())
        }
        Err(e @ Failure::Unreachable(_)) => {
            host.warn(format!("{}: {e}", call.path));
            Attempt::Retry("Radio2Text can't be reached".into())
        }
        Err(e) => {
            host.warn(format!("{}: {e}", call.path));
            let Failure::Status(status, retry_after, _) = e else { unreachable!() };
            // 5xx and busy: again later. 400, 413 and the like: never.
            Attempt::from_status(status, retry_after.as_deref(), format!("Radio2Text answered HTTP {status}"))
        }
    }
}

/// The server's reason for not taking a clip, in the few words the plugin's card counts calls by.
pub fn reason(r: &str) -> &'static str {
    match r {
        "backlog_full" => "enough clips waiting for a label",
        "talkgroup_full" => TALKGROUP_FULL,
        "pending" => "waiting to be approved by Radio2Text",
        "suspended" => "paused by Radio2Text",
        "encrypted" => "encrypted",
        "too_short" => "shorter than Radio2Text takes",
        "needs_update" => "needs a newer Trunk Recorder Pro",
        "too_long" => "longer than Radio2Text takes",
        _ => "not wanted by Radio2Text",
    }
}
