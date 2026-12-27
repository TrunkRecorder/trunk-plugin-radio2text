//! The plugin run as the recorder runs it, against a stand-in for Radio2Text that answers as its
//! docs/intake.md says.

use std::io::{BufReader, PipeWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use trunk_recorder_plugin::testing::{self, Captured, MockServer, Output, Request};
use trunk_recorder_plugin::{
    Action, ConcludedCall, Hello, HostMessage, Outcome, PluginMessage, SiteScope, State, Status, SystemInfo, SystemKind, SystemStatus,
};

use crate::Radio2Text;
use crate::audio::tests::wav;

const KEY: &str = "r2t_abcdefgh_0123456789abcdefghijklmnopqrstuv";
const OTHER: &str = "r2t_zzzzzzzz_0123456789abcdefghijklmnopqrstuv";

fn quota(slots: u32) -> Value {
    json!({
        "instance": { "id": "inst_1", "name": "Attic", "status": "active" },
        // (The same again, as Radio2Text said it to every plugin once.)
        "site": { "id": "inst_1", "name": "Attic", "status": "active" },
        "cap": 50, "waiting": 50 - slots, "slots": slots, "perTalkgroup": 10,
        "talkgroups": [{ "system": "sys1", "talkgroup": 900, "waiting": 10 }],
        "limits": { "minS": 2, "maxS": 30, "maxBytes": 4194304 },
        "reason": if slots > 0 { "" } else { "backlog_full" },
        "message": if slots > 0 { "" } else { "Enough of this instance's clips are waiting for a label." },
        "pollS": 60
    })
}

/// Radio2Text with room, taking the key `KEY`, and answering `POST /clips` with `clip`.
fn radio2text(clip: impl Fn(&Request) -> (u16, String) + Send + Sync + 'static) -> MockServer {
    MockServer::start(move |r| {
        if r.header("authorization") != Some(&format!("Bearer {KEY}")) {
            return (401, json!({ "error": "the instance key isn't one we know: connect the plugin again" }).to_string());
        }
        match r.path.as_str() {
            "/api/v1/instance/quota" => (200, quota(19).to_string()),
            "/api/v1/clips" => clip(r),
            _ => (404, "{}".into()),
        }
    })
}

fn taken(_: &Request) -> (u16, String) {
    (200, json!({ "accepted": true, "clip": "clip_1", "slots": 18 }).to_string())
}

fn settings(server: &str) -> Value {
    // Calls go as they come: the sampling itself is tested in sample.rs.
    json!({ "server": server, "siteKey": KEY, "fillHours": 0, "systems": [{ "shortName": "sys1", "id": 1, "state": "VA" }] })
}

fn call(dir: &Path, tg: u32) -> ConcludedCall {
    testing::call(dir, "sys1", tg)
}

fn run(dir: &Path, config: Value, calls: impl IntoIterator<Item = ConcludedCall>) -> Output {
    let hello = HostMessage::Hello(testing::hello(dir, config));
    testing::run::<Radio2Text>(std::iter::once(hello).chain(calls.into_iter().map(HostMessage::CallConcluded)))
}

fn clips(s: &MockServer) -> Vec<Request> {
    s.requests().into_iter().filter(|r| r.path == "/api/v1/clips").collect()
}

fn meta_of(r: &Request) -> Value {
    serde_json::from_slice(&r.form_field("meta").unwrap()).unwrap()
}

/// The plugin with its input kept open, for what takes time; its settings are saved as the
/// recorder saves them, unless it `refuses`.
struct Live {
    hello: Hello,
    refuses: bool,
    saved: usize,
    input: Option<PipeWriter>,
    said: Captured,
    done: std::thread::JoinHandle<i32>,
}

impl Live {
    fn start(hello: Hello) -> Live {
        let (read, write) = std::io::pipe().unwrap();
        let (host, said) = testing::capture();
        let done = std::thread::spawn(move || trunk_recorder_plugin::serve::<Radio2Text>(BufReader::new(read), host));
        let mut l = Live { hello: hello.clone(), refuses: false, saved: 0, input: Some(write), said, done };
        l.tell(&HostMessage::Hello(hello));
        l
    }
    fn tell(&mut self, m: &HostMessage) {
        writeln!(self.input.as_mut().unwrap(), "{}", serde_json::to_string(m).unwrap()).unwrap();
    }
    fn answer_saves(&mut self) {
        let asked = self
            .said
            .output()
            .messages
            .into_iter()
            .filter_map(|m| if let PluginMessage::SettingsSave { request, settings } = m { Some((request, settings)) } else { None });
        for (request, settings) in asked.skip(self.saved).collect::<Vec<_>>() {
            self.saved += 1;
            if !self.refuses {
                let config = self.hello.config.as_object_mut().unwrap();
                config.extend(settings);
                config.retain(|_, v| !v.is_null());
                self.tell(&HostMessage::Settings(self.hello.clone()));
            }
            self.tell(&HostMessage::SettingsSaved { request, ok: !self.refuses, message: String::new() });
        }
    }
    fn until(&mut self, what: &str, is: impl Fn(&Output) -> bool) {
        let t = Instant::now();
        while !is(&self.said.output()) {
            self.answer_saves();
            assert!(t.elapsed() < Duration::from_secs(10), "waited for {what}: {:?}", self.said.output().messages);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn stop(mut self) -> Output {
        drop(self.input.take());
        self.done.join().unwrap();
        self.said.output()
    }
}

/// The settings it asked to be saved, in order.
fn saves(o: &Output) -> Vec<Value> {
    let of = |m: &PluginMessage| if let PluginMessage::SettingsSave { settings, .. } = m { Some(Value::Object(settings.clone())) } else { None };
    o.messages.iter().filter_map(of).collect()
}

fn press_connect() -> HostMessage {
    HostMessage::Action(Action { request: 7, action: "connect".into(), value: json!({}) })
}

/// Pairing as the server does it: waiting until `approved`, then the key once.
fn pairing_server(approved: Arc<Mutex<bool>>) -> MockServer {
    MockServer::start(move |r| match r.path.as_str() {
        "/api/v1/pair/start" => {
            let host = r.header("host").unwrap();
            let url = format!("http://{host}/pair?code=k3v9x2ma");
            (200, json!({ "code": "k3v9x2ma", "secret": "s".repeat(32), "url": url, "expiresAt": 1, "pollS": 1 }).to_string())
        }
        "/api/v1/pair/claim" => {
            let b: Value = serde_json::from_slice(&r.body).unwrap();
            assert_eq!(b, json!({ "code": "k3v9x2ma", "secret": "s".repeat(32) }));
            if *approved.lock().unwrap() {
                (200, json!({ "status": "paired", "key": KEY, "instance": { "id": "inst_1", "name": "Attic", "status": "active" }, "site": { "id": "inst_1", "name": "Attic", "status": "active" } }).to_string())
            } else {
                (200, json!({ "status": "waiting", "pollS": 1 }).to_string())
            }
        }
        "/api/v1/instance/quota" if r.header("authorization") == Some(&format!("Bearer {KEY}")) => (200, quota(19).to_string()),
        "/api/v1/clips" => taken(r),
        _ => (401, "{}".into()),
    })
}

#[test]
fn connecting_shows_a_link_and_keeps_the_key_to_itself() {
    let (dir, approved) = (testing::temp_dir("r2t-pair"), Arc::new(Mutex::new(false)));
    let server = pairing_server(approved.clone());
    let config = json!({ "server": server.url(), "fillHours": 0, "systems": [{ "shortName": "sys1", "id": 1, "state": "VA" }] });
    let hello = testing::hello(&dir, config);
    let mut live = Live::start(hello.clone());
    live.until("a notice", |o| o.notices().get("connect").is_some_and(|n| n.1.starts_with("Not connected. Press Connect")));
    live.tell(&HostMessage::CallConcluded(call(&dir, 1)));
    live.tell(&press_connect());
    let link = format!("{}/pair?code=k3v9x2ma", server.url());
    live.until("the button's answer", |o| {
        o.messages.iter().any(
            |m| matches!(m, PluginMessage::ActionResult { request: 7, ok: true, message } if message.ends_with(&link) && message.contains("code is k3v9x2ma:")),
        )
    });
    // The link: on the form as an address to press, and in a notice for when the form can't be changed.
    live.until("the link", |o| {
        saves(o).iter().any(|s| s["connectUrl"] == json!(link) && s["connectCode"] == "k3v9x2ma")
            && o.notices()["connect"].1.contains(&link)
            && o.notices()["connect"].1.contains("(its code is k3v9x2ma)")
    });
    assert_eq!(serde_json::from_slice::<Value>(&server.requests()[0].body).unwrap(), json!({ "recorder": "sys1" }));

    // Stopped while it waits: it goes on waiting when it's started again.
    let first = live.stop();
    assert_eq!(first.results()[0].1, Outcome::Skipped);
    assert_eq!(first.results()[0].2, "not connected to Radio2Text");
    let mut live = Live::start(hello);
    live.until("the link again", |o| o.notices().get("connect").is_some_and(|n| n.1.contains(&link)));
    *approved.lock().unwrap() = true;
    live.until("the connection", |o| saves(o).iter().any(|s| s["connection"] == "Connected as Attic") && !o.notices().contains_key("connect"));
    live.tell(&HostMessage::CallConcluded(call(&dir, 2)));
    live.until("a clip", |o| o.results().iter().any(|r| r.1 == Outcome::Ok));
    let second = live.stop();
    assert_eq!(clips(&server)[0].header("authorization"), Some(format!("Bearer {KEY}").as_str()));

    // The key is in its own folder, for its own user, and was never said.
    let file = dir.join("data/connection.json");
    assert!(std::fs::read_to_string(&file).unwrap().contains(KEY));
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
    for o in [first, second] {
        assert!(!serde_json::to_string(&o.messages).unwrap().contains(&KEY[13..]));
    }
}

#[test]
fn a_link_that_ran_out_says_so() {
    let dir = testing::temp_dir("r2t-lapsed");
    let server = MockServer::start(|r| match r.path.as_str() {
        "/api/v1/pair/start" => {
            (200, json!({ "code": "k3v9x2ma", "secret": "s", "url": "https://radio2text.com/pair?code=k3v9x2ma", "expiresAt": 1, "pollS": 1 }).to_string())
        }
        _ => (404, json!({ "error": "that code isn't waiting" }).to_string()),
    });
    let mut live = Live::start(testing::hello(&dir, json!({ "server": server.url() })));
    live.tell(&press_connect());
    live.until("the end of it", |o| o.notices().get("connect").is_some_and(|n| n.1.contains("ran out")));
    live.stop();
}

#[test]
fn a_server_that_cant_be_reached_fails_the_button() {
    let dir = testing::temp_dir("r2t-noserver");
    let hello = HostMessage::Hello(testing::hello(&dir, json!({ "server": "http://127.0.0.1:9" })));
    let out = testing::run::<Radio2Text>([hello, press_connect()]);
    assert!(
        out.messages.iter().any(|m| matches!(m, PluginMessage::ActionResult { ok: false, message, .. } if message.starts_with("Radio2Text didn't answer")))
    );
}

/// Connecting replaces a key that was pasted, even if the recorder won't clear it from the settings.
#[test]
fn connecting_replaces_a_pasted_key() {
    for refuses in [false, true] {
        connecting_replaces(refuses);
    }
}

fn connecting_replaces(refuses: bool) {
    let (dir, server) = (testing::temp_dir("r2t-paste"), pairing_server(Arc::new(Mutex::new(true))));
    let mut config = settings(server.url());
    config["siteKey"] = json!(OTHER);
    let mut live = Live::start(testing::hello(&dir, config));
    live.refuses = refuses;
    live.until("the refusal", |o| o.notices().get("connect").is_some_and(|n| n.0 == State::Error && n.1.contains("any more")));
    live.tell(&press_connect());
    live.until("the connection", |o| saves(o).iter().any(|s| s["siteKey"].is_null() && s.as_object().unwrap().contains_key("siteKey")));
    live.tell(&HostMessage::CallConcluded(call(&dir, 2)));
    live.until("a clip", |o| o.results().iter().any(|r| r.1 == Outcome::Ok));
    if !refuses {
        assert_eq!(live.hello.config.get("siteKey"), None);
        assert!(saves(&live.said.output()).len() <= 4, "it doesn't save the same over and over");
    }
    live.stop();
}

/// The recorder's own systems are put in the list, keeping what was set of those there; and a
/// system says it needs a state.
#[test]
fn the_systems_are_filled_in() {
    let (dir, server) = (testing::temp_dir("r2t-systems"), radio2text(taken));
    let mut config = settings(server.url());
    config["systems"] = json!([{ "shortName": "old name", "id": 1, "state": "va", "domain": "fire" }, { "shortName": "off for now", "id": 9, "state": "MD" }]);
    let mut hello = testing::hello(&dir, config);
    hello.systems.push(SystemInfo { index: 1, id: 2, short_name: "marine".into(), kind: SystemKind::Conventional, ..Default::default() });
    let mut there = call(&dir, 5);
    there.call.system_id = 2;
    let out = testing::run::<Radio2Text>([HostMessage::Hello(hello), HostMessage::CallConcluded(there), HostMessage::CallConcluded(call(&dir, 6))]);
    let saved = saves(&out).into_iter().find_map(|s| s.get("systems").cloned()).unwrap();
    let of = |i: usize| (saved[i]["shortName"].as_str().unwrap(), saved[i]["id"].as_u64().unwrap(), saved[i]["state"].as_str().unwrap());
    assert_eq!((of(0), of(1), of(2)), (("sys1", 1, "va"), ("off for now", 9, "MD"), ("marine", 2, "")));
    let n = &out.notices()["places"];
    assert!(n.0 == State::Warning && n.1.contains("marine: set its State") && !n.1.contains("sys1"), "{n:?}");
    let r = out.results();
    assert_eq!(r.iter().find(|r| r.0.contains("/5-")).unwrap().2, "its system has no state");
    assert_eq!(r.iter().find(|r| r.0.contains("/6-")).unwrap().1, Outcome::Ok);
    let system = &meta_of(&clips(&server)[0])["system"];
    assert_eq!((&system["state"], &system["county"]), (&json!("VA"), &Value::Null), "the state alone");
}

#[test]
fn what_is_sent() {
    let (dir, server) = (testing::temp_dir("r2t-sent"), radio2text(taken));
    let samples: Vec<i16> = (0..24_000).map(|i| ((i * 37) % 2000) as i16 - 1000).collect();
    let mut c = call(&dir, 101);
    std::fs::write(&c.files.wav, wav(&samples)).unwrap();
    let r = &mut c.call;
    (r.signal, r.noise, r.snr, r.clean_voice_pct) = (Some(-41.2), Some(-78.0), None, Some(99.1));
    (r.voice_mode, r.nac, r.start_time_ms) = ("p25".into(), "293".into(), 1_700_000_101_250);
    (r.talkgroup_tag, r.talkgroup_description, r.talkgroup_group_tag, r.talkgroup_group) =
        ("FD DISP".into(), "Dispatch".into(), "Fire Dispatch".into(), "Fire".into());
    r.error_list = serde_json::from_value(json!([{ "frames": 100, "bad_frames": 1, "error_count": 9 }, { "frames": 50, "bad_frames": 2 }])).unwrap();
    r.src_list = serde_json::from_value(json!([
        { "src": 1116743, "pos": 0, "tag": "E14", "tag_ota": "ENG 14", "lat": 38.123456, "lon": -77.654321 },
        { "src": 1116801, "pos": 1.32, "tag_ota": "M5", "lat": 38.2, "lon": -77.2, "gps": "38.9,-77.9" }
    ]))
    .unwrap();
    (r.site, r.freq_error, r.stop_time_ms, r.emergency, r.patched_talkgroups) = ("Tower 2".into(), -113, 1_700_000_104_300, true, vec![101, 102]);
    r.end_reason = serde_json::from_value(json!("terminator")).unwrap();
    r.extra.insert("vocoder".into(), json!("fixed"));
    r.tones =
        serde_json::from_value(json!([{ "type": "tone", "value": "781.25", "pos": 0.1, "len": 0.4, "src": 1116743, "origin": "audio", "gps": "38.9,-77.9" }]))
            .unwrap();
    r.tone_patterns = serde_json::from_value(json!([{ "pattern": "two_tone", "tones": [781.25, 875.0], "lengths": [0.4, 0.5], "format": "Quick Call II", "pos": 0.1, "len": 0.9, "src": 1116743, "text": "two-tone" }])).unwrap();
    r.src_list[1].emergency = true;
    r.src_list[1].time = 1_700_000_102;
    let identity = serde_json::from_value(json!({ "wacn": 0xBEE00, "sysId": 0x1A2 })).unwrap();
    let status = SystemStatus { scope: SiteScope { system_id: 1, identity, ..Default::default() }, ..Default::default() };
    let mut hello = testing::hello(&dir, settings(server.url()));
    hello.systems[0].name = "County Public Safety".into();
    let out = testing::run::<Radio2Text>([
        HostMessage::Hello(hello),
        HostMessage::Status(Status { systems: vec![status], ..Default::default() }),
        HostMessage::CallConcluded(c.clone()),
    ]);
    assert_eq!(out.results(), [(c.path, Outcome::Ok, String::new(), String::new())], "{:?}", out.messages);
    let r = &clips(&server)[0];
    assert_eq!(r.header("authorization"), Some(format!("Bearer {KEY}").as_str()));
    assert_eq!(
        meta_of(r),
        json!({
            "system": { "shortName": "sys1", "name": "County Public Safety", "type": "p25", "wacn": "BEE00", "sysId": "1A2", "nac": "293", "state": "VA" },
            "talkgroup": { "number": 101, "alpha": "FD DISP", "description": "Dispatch", "tag": "Fire Dispatch", "category": "Fire", "domain": "fire" },
            "startedAt": 1_700_000_101_250i64, "freqHz": 851012500, "audioType": "digital", "voiceMode": "p25", "encrypted": false,
            "signal": -41.2, "noise": -78.0, "cleanVoicePct": 99.1, "errorCount": 2, "frames": 150, "badFrames": 3, "loudnessLeveled": true,
            "recorderVersion": "0", "pluginVersion": env!("CARGO_PKG_VERSION"), "vocoder": "fixed",
            "heardFrom": "Tower 2", "freqErrorHz": -113, "stoppedAt": 1_700_000_104_300i64, "endReason": "terminator", "emergency": true, "patchedTalkgroups": [101, 102],
            "tones": [{ "type": "tone", "value": "781.25", "pos": 0.1, "len": 0.4, "unit": 1116743 }],
            "tonePatterns": [{ "pattern": "two_tone", "tones": [781.25, 875.0], "lengths": [0.4, 0.5], "format": "Quick Call II", "pos": 0.1, "len": 0.9, "unit": 1116743 }],
            "sources": [{ "unit": 1116743, "tag": "E14", "pos": 0.0, "emergency": false }, { "unit": 1116801, "tag": "M5", "pos": 1.32, "at": 1_700_000_102_000i64, "emergency": true }]
        })
    );
    // Where the radios were is nowhere in what's sent.
    let body = String::from_utf8_lossy(&r.body);
    for gone in ["38.1", "77.6", "38.2", "77.2", "38.9", "77.9", "\"lat\"", "\"lon\"", "gps"] {
        assert!(!body.contains(gone), "{gone}");
    }
    assert_eq!(r.form_file_name("audio").unwrap(), "call.flac");
    assert!(r.form_field("frames").is_none(), "this call has no frames file");
    let flac = r.form_field("audio").unwrap();
    let back: Vec<i16> = claxon::FlacReader::new(flac.as_slice()).unwrap().samples().map(|s| s.unwrap() as i16).collect();
    assert_eq!(back, samples);
}

#[test]
fn an_analog_call_has_no_voice_frames_to_count() {
    let (dir, server) = (testing::temp_dir("r2t-analog"), radio2text(taken));
    let mut c = call(&dir, 0);
    (c.call.audio_type, c.call.voice_mode, c.call.freq) = ("analog".into(), "am".into(), 121_500_000);
    run(&dir, settings(server.url()), [c]);
    let m = meta_of(&clips(&server)[0]);
    assert_eq!(
        (&m["audioType"], &m["voiceMode"], &m["talkgroup"]["number"], &m["talkgroup"]["domain"]),
        (&json!("analog"), &json!("am"), &json!(0), &json!("aviation"))
    );
    for k in ["errorCount", "frames", "badFrames", "signal", "cleanVoicePct"] {
        assert!(m.get(k).is_none(), "{k}");
    }
}

/// Calls that aren't for the dataset don't leave the recorder.
#[test]
fn what_isnt_sent() {
    let (dir, server) = (testing::temp_dir("r2t-unfit"), radio2text(taken));
    let changed = |tg: u32, f: fn(&mut trunk_recorder_plugin::CallRecord)| {
        let mut c = call(&dir, tg);
        f(&mut c.call);
        c
    };
    let tone = |c: &mut trunk_recorder_plugin::CallRecord| c.tones = serde_json::from_value(json!([{ "type": "tone", "pos": 0, "len": 2 }])).unwrap();
    let calls = [
        (changed(1, |c| c.encrypted = true), "encrypted"),
        (changed(2, |c| c.decrypted = true), "encrypted"),
        (changed(3, |c| c.src_list[0].encrypted = true), "encrypted"),
        (changed(4, |c| c.call_length_ms = 1999), "shorter than Radio2Text takes"),
        (changed(5, |c| c.call_length_ms = 30_001), "longer than Radio2Text takes"),
        (changed(6, |c| (c.call_length, c.call_length_ms) = (0.0, 0)), "no audio"),
        (changed(7, tone), "mostly tones"),
        (changed(9, |c| c.clock_off = true), "the recorder's clock was off"),
        (changed(8, |c| c.system_id = 44), "not a system it's on for"),
        (changed(150, |_| {}), "talkgroup filter"),
        (changed(900, |_| {}), "enough clips from its talkgroup waiting"),
    ];
    let mut config = settings(server.url());
    config["systems"][0]["talkgroupMode"] = json!("allBut");
    config["systems"][0]["talkgroupDeny"] = json!(["100-199"]);
    let out = run(&dir, config.clone(), calls.iter().map(|c| c.0.clone()));
    let got: Vec<_> = out.results().into_iter().map(|r| (r.0, r.1, r.2)).collect();
    let want: Vec<_> = calls.iter().map(|(c, why)| (c.path.clone(), Outcome::Skipped, why.to_string())).collect();
    assert_eq!(got, want);
    assert!(clips(&server).is_empty());
}

/// Each answer that isn't a clip taken: what the call is reported as.
#[test]
fn answers() {
    let refused = |reason: &str| (200, json!({ "accepted": false, "reason": reason, "message": "In words.", "slots": 0 }).to_string());
    let cases = [
        ((200, json!({ "accepted": true, "duplicate": true, "clip": "clip_1", "slots": 18 }).to_string()), Outcome::Ok, "", None),
        (refused("backlog_full"), Outcome::Skipped, "enough clips waiting for a label", Some(State::Ok)),
        (refused("pending"), Outcome::Skipped, "waiting to be approved by Radio2Text", Some(State::Ok)),
        (refused("suspended"), Outcome::Skipped, "paused by Radio2Text", Some(State::Warning)),
        (refused("talkgroup_full"), Outcome::Skipped, "enough clips from its talkgroup waiting", None),
        (refused("encrypted"), Outcome::Skipped, "encrypted", None),
        (refused("too_short"), Outcome::Skipped, "shorter than Radio2Text takes", None),
        (refused("too_long"), Outcome::Skipped, "longer than Radio2Text takes", None),
        (refused("something_new"), Outcome::Skipped, "not wanted by Radio2Text", None),
        ((400, json!({ "error": "startedAt: when the call began" }).to_string()), Outcome::Failed, "Radio2Text answered HTTP 400", None),
        ((413, json!({ "error": "too big" }).to_string()), Outcome::Failed, "Radio2Text answered HTTP 413", None),
    ];
    for (answer, outcome, why, notice) in cases {
        let dir = testing::temp_dir("r2t-answers");
        let a = answer.clone();
        let server = radio2text(move |_| a.clone());
        let mut live = Live::start(testing::hello(&dir, settings(server.url())));
        live.tell(&HostMessage::CallConcluded(call(&dir, 1)));
        live.until("a result", |o| !o.results().is_empty());
        if let Some(state) = notice {
            live.until("the notice", |o| o.notices().get("quota") == Some(&(state, "In words.".into())));
            // Nothing more is sent until the quota says so.
            live.tell(&HostMessage::CallConcluded(call(&dir, 2)));
            live.until("the next call's result", |o| o.results().len() == 2);
        }
        let out = live.stop();
        let r = &out.results()[0];
        assert_eq!((r.1, r.2.as_str()), (outcome, why), "{answer:?}");
        assert_eq!(clips(&server).len(), 1, "sent once: {answer:?}");
        if answer.0 >= 400 {
            let said = serde_json::from_str::<Value>(&answer.1).unwrap()["error"].as_str().unwrap().to_string();
            assert!(out.logs().iter().any(|l| l.1.contains(&said)), "why is in the log: {:?}", out.logs());
        }
    }
}

/// A key that's been replaced: said once, and nothing more is asked or sent.
#[test]
fn a_key_not_known_any_more_stops_it() {
    let dir = testing::temp_dir("r2t-401");
    let server = MockServer::start(|r| if r.path.ends_with("quota") { (200, quota(19).to_string()) } else { (401, "{}".into()) });
    let mut live = Live::start(testing::hello(&dir, settings(server.url())));
    live.tell(&HostMessage::CallConcluded(call(&dir, 1)));
    live.until("the notice", |o| o.notices().get("connect").is_some_and(|n| n.0 == State::Error && n.1.contains("Press Connect")));
    live.tell(&HostMessage::CallConcluded(call(&dir, 2)));
    live.until("the next call's result", |o| o.results().len() == 2);
    let out = live.stop();
    assert_eq!((out.results()[0].1, out.results()[0].2.as_str()), (Outcome::Failed, "Radio2Text doesn't know the key: connect again"));
    assert_eq!((out.results()[1].1, out.results()[1].2.as_str()), (Outcome::Skipped, "not connected to Radio2Text"));
    assert_eq!(server.requests().len(), 2, "the quota and one clip");
}

/// A server in trouble: the call is kept, and sent when it's better.
#[test]
fn a_server_error_is_tried_again() {
    let (dir, down) = (testing::temp_dir("r2t-503"), Arc::new(Mutex::new(true)));
    let d = down.clone();
    let server = radio2text(move |r| if *d.lock().unwrap() { (503, String::new()) } else { taken(r) });
    let c = call(&dir, 1);
    let out = run(&dir, settings(server.url()), [c.clone()]);
    assert!(out.results().is_empty(), "{:?}", out.results());
    assert_eq!(std::fs::read_to_string(dir.join("data/queue.jsonl")).unwrap().lines().count(), 1);
    *down.lock().unwrap() = false;
    let out = run(&dir, settings(server.url()), []);
    assert_eq!(out.results(), [(c.path, Outcome::Ok, String::new(), String::new())]);
    let sent = clips(&server);
    assert_eq!(sent[0].form_field("audio"), sent[1].form_field("audio"), "the same bytes, so the server knows it if it had it");
}

#[test]
fn no_room_sends_nothing_and_says_why() {
    let dir = testing::temp_dir("r2t-full");
    let server = MockServer::start(|_| (200, quota(0).to_string()));
    let out = run(&dir, settings(server.url()), [call(&dir, 1)]);
    assert_eq!((out.results()[0].1, out.results()[0].2.as_str()), (Outcome::Skipped, "enough clips waiting for a label"));
    assert_eq!(out.notices()["quota"], (State::Ok, "Enough of this instance's clips are waiting for a label.".into()));
    assert!(clips(&server).is_empty());
    let m = out.metrics().last().unwrap().extra.clone();
    assert_eq!((&m["waiting for a label"], &m["most waiting"], &m["room for"]), (&json!(50), &json!(50), &json!(0)));
}

/// Sampling: of the calls in a window one goes, and the rest are skipped; the queue's metrics carry the plugin's figures.
#[test]
fn one_call_of_a_window_is_sent() {
    let (dir, server) = (testing::temp_dir("r2t-window"), radio2text(taken));
    let mut config = settings(server.url());
    config["fillHours"] = json!(12);
    let out = run(&dir, config, (1..=6).map(|tg| call(&dir, tg)));
    let r = out.results();
    assert_eq!(r.len(), 6);
    assert_eq!(r.iter().filter(|r| r.1 == Outcome::Ok).count(), 1);
    assert_eq!(r.iter().filter(|r| r.2 == "not picked for the sample").count(), 5);
    assert_eq!(clips(&server).len(), 1);
    assert!(out.metrics().iter().any(|m| m.queued.is_some() && m.extra["room for"] == json!(18) && m.extra["skipped, not picked for the sample"] == json!(5)));
}

#[test]
fn a_server_that_doesnt_answer_is_said_and_nothing_is_lost_to_it() {
    let dir = testing::temp_dir("r2t-down");
    let out = run(&dir, settings("http://127.0.0.1:9"), [call(&dir, 1)]);
    assert!(out.ready());
    assert_eq!(out.results()[0].1, Outcome::Skipped);
    assert!(out.notices()["server"].1.contains("isn't answering"));
}

#[test]
fn settings_that_cant_be_used_say_so() {
    let dir = testing::temp_dir("r2t-config");
    let bad = |config: Value| {
        let out = run(&dir, config, []);
        assert_eq!(out.exit_code, trunk_recorder_plugin::EXIT_CONFIG);
        out.status().unwrap().1
    };
    assert!(bad(json!({ "server": "radio2text.com" })).starts_with("Server: a web address"));
    assert!(bad(json!({ "server": "http://radio2text.com" })).starts_with("Server: https://"));
    let mut c = settings("http://127.0.0.1:9");
    c["systems"][0]["talkgroupMode"] = json!("only");
    assert!(bad(c).starts_with("sys1's talkgroups"));
    // A key that isn't one isn't sent anywhere.
    let server = radio2text(taken);
    let mut c = settings(server.url());
    c["siteKey"] = json!("my key");
    assert!(run(&dir, c, []).notices()["connect"].1.starts_with("The instance key isn't one"));
    assert!(server.requests().is_empty());
}

/// What the recorder draws: the button, the link once there's one, and the systems' list.
#[test]
fn the_form() {
    let m = trunk_recorder_plugin::describe::<Radio2Text>();
    let c = m.config.unwrap();
    assert!(m.live_settings && m.system_config.is_none(), "or the recorder refuses to save its settings for it");
    assert_eq!(c["x-actions"][0]["id"], crate::settings::CONNECT);
    assert_eq!(c["x-actions"][0]["x-enabled-when"], json!({ "connection": "" }), "greyed once it's connected");
    let p = &c["properties"];
    assert_eq!(
        (&p["connectUrl"]["readOnly"], &p["connectUrl"]["format"], &p["connectUrl"]["x-open"]),
        (&json!(true), &json!("uri"), &json!("Approve on Radio2Text"))
    );
    // The code to match is a callout, above the link, and there only while there's one.
    assert_eq!((&p["connectCode"]["readOnly"], &p["connectCode"]["x-callout"]), (&json!(true), &json!(true)));
    assert_eq!(p["connectCode"]["x-when"], json!({ "connectCode": { "not": "" } }));
    let order: Vec<&str> = c["x-order"].as_array().map(|o| o.iter().filter_map(|k| k.as_str()).collect()).unwrap_or_default();
    if !order.is_empty() {
        assert!(order.iter().position(|k| *k == "connectCode") < order.iter().position(|k| *k == "connectUrl"));
    }
    assert_eq!((&p["siteKey"]["x-secret"], &p["systems"]["x-fixed"]), (&json!(true), &json!(true)));
    let item = &p["systems"]["items"];
    assert_eq!(
        (&item["type"], &item["x-title"], &item["properties"]["enabled"]),
        (&json!("object"), &json!("shortName"), &Value::Null),
        "no switch of its own: the recorder's is the one"
    );
    assert_eq!(item["x-order"], json!(["shortName", "id", "state", "domain", "talkgroupMode", "talkgroupAllow", "talkgroupDeny"]));
    let example: Value = serde_json::from_slice(&std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/settings.json")).unwrap()).unwrap();
    assert_eq!(example["config"]["systems"][0].as_object().unwrap().len(), 4);
    serde_json::from_value::<crate::settings::Config>(example["config"].clone()).unwrap();
}

/// The `frames` part, for when the recorder has a call's (`frames_file` in upload.rs).
#[test]
fn a_frames_file_goes_with_the_clip() {
    let (dir, server) = (testing::temp_dir("r2t-with-frames"), radio2text(taken));
    let file = dir.join("a.frames.jsonl");
    std::fs::write(&file, "{\"pos_ms\":0}\n").unwrap();
    let frames = crate::audio::frames_part(Some(&file)).unwrap();
    let audio = crate::audio::audio_of(wav(&[1; 16_000]));
    assert!(crate::api::Api::new(server.url()).clip(KEY, &json!({}), &audio, Some(&frames), crate::api::SEND).unwrap().accepted);
    let r = &clips(&server)[0];
    assert_eq!((r.form_field("frames"), r.form_file_name("frames")), (Some(frames), Some("frames.jsonl.gz".into())));
    assert_eq!(r.form_field("audio"), Some(audio.bytes));
}

/// A call held or waiting to be tried again is by the settings there are when it goes.
#[test]
fn what_is_turned_off_isnt_sent_after_all() {
    let (dir, server) = (testing::temp_dir("r2t-turned-off"), radio2text(taken));
    let mut config = settings(server.url());
    config["fillHours"] = json!(12);
    let mut live = Live::start(testing::hello(&dir, config.clone()));
    live.until("the quota", |o| o.metrics().iter().any(|m| m.extra.contains_key("room for")));
    live.tell(&HostMessage::CallConcluded(call(&dir, 150)));
    config["systems"][0]["talkgroupMode"] = json!("allBut");
    config["systems"][0]["talkgroupDeny"] = json!(["150"]);
    live.tell(&HostMessage::Settings(testing::hello(&dir, config.clone())));
    live.until("its result", |o| !o.results().is_empty());
    assert_eq!(live.stop().results()[0].2, "talkgroup filter");
    assert!(clips(&server).is_empty());

    // One left by the last run.
    let (dir, down) = (testing::temp_dir("r2t-turned-off-2"), radio2text(|_| (503, String::new())));
    assert!(run(&dir, settings(down.url()), [call(&dir, 150)]).results().is_empty());
    config["server"] = json!(server.url());
    let out = run(&dir, config, []);
    assert_eq!((out.results()[0].1, out.results()[0].2.as_str()), (Outcome::Skipped, "talkgroup filter"));
    assert!(clips(&server).is_empty());
}

/// A server that takes a clip and never answers doesn't hold the recorder up, or lose the clips on their way.
#[test]
fn a_server_that_hangs_loses_nothing_as_it_stops() {
    let (dir, over) = (testing::temp_dir("r2t-hangs"), Arc::new(Mutex::new(false)));
    let asked = Arc::new(Mutex::new(0));
    let (o, a) = (over.clone(), asked.clone());
    let hangs = radio2text(move |_| {
        *a.lock().unwrap() += 1;
        while !*o.lock().unwrap() {
            std::thread::sleep(Duration::from_millis(20));
        }
        (503, String::new())
    });
    let calls: Vec<_> = (1..=4).map(|tg| call(&dir, tg)).collect();
    let mut live = Live::start(testing::hello(&dir, settings(hangs.url())));
    for c in &calls {
        live.tell(&HostMessage::CallConcluded(c.clone()));
    }
    let t = Instant::now();
    while *asked.lock().unwrap() == 0 {
        assert!(t.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    let t = Instant::now();
    let out = live.stop();
    assert!(t.elapsed() < Duration::from_secs(12), "{:?}", t.elapsed());
    assert!(out.results().is_empty(), "{:?}", out.results());
    let server = radio2text(taken);
    let out = run(&dir, settings(server.url()), []);
    let mut sent: Vec<_> = out.results().into_iter().map(|r| (r.0, r.1)).collect();
    sent.sort_by(|a, b| a.0.cmp(&b.0));
    let mut want: Vec<_> = calls.into_iter().map(|c| (c.path, Outcome::Ok)).collect();
    want.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(sent, want);
    assert_eq!(clips(&server).len(), 4, "each once");
    assert_eq!(std::fs::read_to_string(dir.join("data/unsent.jsonl")).unwrap(), "");
    *over.lock().unwrap() = true;
}

/// A server that's gone: calls aren't picked only to fail, and it goes on when it's back.
#[test]
fn nothing_is_picked_while_it_isnt_answering() {
    let (dir, down) = (testing::temp_dir("r2t-gone"), Arc::new(Mutex::new(false)));
    let d = down.clone();
    let server = MockServer::start(move |r| {
        if *d.lock().unwrap() {
            return (503, String::new());
        }
        let mut q = quota(19);
        q["pollS"] = json!(1);
        if r.path.ends_with("quota") { (200, q.to_string()) } else { taken(r) }
    });
    let mut config = settings(server.url());
    config["fillHours"] = json!(12);
    let mut live = Live::start(testing::hello(&dir, config));
    live.until("the quota", |o| o.metrics().iter().any(|m| m.extra.contains_key("room for")));
    live.tell(&HostMessage::CallConcluded(call(&dir, 1)));
    *down.lock().unwrap() = true;
    live.until("the held call's result", |o| !o.results().is_empty());
    live.tell(&HostMessage::CallConcluded(call(&dir, 2)));
    live.until("the next one's", |o| o.results().len() == 2);
    for r in live.said.output().results() {
        assert_eq!((r.1, r.2.as_str()), (Outcome::Skipped, "Radio2Text isn't answering"));
    }
    *down.lock().unwrap() = false;
    live.until("an answer", |o| !o.notices().contains_key("server"));
    live.tell(&HostMessage::CallConcluded(call(&dir, 3)));
    let out = live.stop();
    assert_eq!(out.results()[2].1, Outcome::Ok);
    assert_eq!(clips(&server).len(), 1);
}

/// Only a clip that was taken counts as sent from its talkgroup.
#[test]
fn a_clip_that_wasnt_taken_isnt_counted() {
    for (accepted, counted) in [(true, true), (false, false)] {
        let dir = testing::temp_dir("r2t-counted");
        let answer = json!({ "accepted": accepted, "reason": "talkgroup_full", "slots": 5 }).to_string();
        let server = radio2text(move |_| (200, answer.clone()));
        let mut live = Live::start(testing::hello(&dir, settings(server.url())));
        live.tell(&HostMessage::CallConcluded(call(&dir, 7)));
        live.until("a result", |o| !o.results().is_empty());
        // (Counted by the engine as it takes the next thing.)
        std::thread::sleep(Duration::from_millis(200));
        live.stop();
        assert_eq!(std::fs::read_to_string(dir.join("data/sampled.json")).is_ok_and(|s| s.contains("\"1/7\"")), counted);
    }
}

/// The same transmission recorded from two sites of a system is one clip.
#[test]
fn another_sites_copy_isnt_sent() {
    for fill_hours in [0, 12] {
        let (dir, server) = (testing::temp_dir("r2t-copy"), radio2text(taken));
        let calls = [1, 2, 3].map(|n| {
            let mut c = call(&dir, n);
            c.call.transmission_id = if n < 3 { "t1".into() } else { String::new() };
            c
        });
        let mut config = settings(server.url());
        config["fillHours"] = json!(fill_hours);
        let out = run(&dir, config, calls.clone());
        let r = out.results();
        assert_eq!(r.iter().find(|r| r.0 == calls[1].path).unwrap().2, "another site's copy of a call picked already");
        assert_eq!(clips(&server).len(), if fill_hours == 0 { 2 } else { 1 });
    }
}

/// A link nobody can say is approved any more isn't asked about for ever.
#[test]
fn a_link_runs_out_though_the_server_is_gone() {
    for (until, lapses) in [(1u64, true), (u32::MAX as u64, false)] {
        let dir = testing::temp_dir("r2t-gone-link");
        let server = MockServer::start(|_| (503, String::new()));
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let pairing = json!({ "server": server.url(), "code": "k3v9x2ma", "secret": "s", "url": "https://radio2text.com/pair", "pollS": 1, "until": until });
        let kept = json!({ "key": "", "server": "", "replaced": "", "pairing": pairing });
        std::fs::write(dir.join("data/connection.json"), kept.to_string()).unwrap();
        let mut live = Live::start(testing::hello(&dir, json!({ "server": server.url() })));
        if lapses {
            live.until("the end of it", |o| o.notices().get("connect").is_some_and(|n| n.1.contains("ran out")));
        } else {
            live.until("a question", |_| !server.requests().is_empty());
            std::thread::sleep(Duration::from_millis(1500));
            assert!(live.said.output().notices()["connect"].1.starts_with("Approve this recorder"));
        }
        live.stop();
        assert_eq!(server.requests().len(), 1);
    }
}

/// A redirect isn't followed (the key would go with it), nor taken for the key being refused.
#[test]
fn a_redirect_isnt_followed() {
    use std::io::Read;
    let dir = testing::temp_dir("r2t-redirect");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let a = asked.clone();
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut b = [0; 4096];
            let n = s.read(&mut b).unwrap_or(0);
            a.lock().unwrap().push(String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or("").to_string());
            let _ = s.write_all(b"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let mut live = Live::start(testing::hello(&dir, settings(&format!("http://{at}"))));
    live.until("the notice", |o| o.notices().contains_key("server"));
    assert!(!live.stop().notices().contains_key("connect"));
    assert!(asked.lock().unwrap().iter().all(|l| l.starts_with("GET /api/v1/instance/quota ")), "{asked:?}");
}
