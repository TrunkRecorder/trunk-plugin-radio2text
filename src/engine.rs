//! The plugin's own thread: it connects the recorder, asks what's wanted, chooses calls and hands
//! them to the upload queue. Everything that happens comes to it as a message ([`Msg`]), in order,
//! so nothing here is shared but what the uploads read ([`Shared`]).

use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Map, Value, json};
use trunk_recorder_plugin::{CallQueue, ConcludedCall, Host, Metrics, Outcome, PluginMessage, QueueOptions, Reply, State};

use crate::api::{Api, Claim, Failure, Quota};
use crate::meta::{started_ms, tone_share};
use crate::sample::{Candidate, History, NO_ROOM, NOT_PICKED, Offer, Sampler};
use crate::settings::{Conf, Sys};
use crate::store::{Pairing, Store, is_key, which};
use crate::unsent::Unsent;
use crate::upload::{Ended, NOT_CONNECTED, Shared, reason, upload};

pub enum Msg {
    Call(Box<ConcludedCall>),
    /// The Connect button was pressed.
    Connect(Reply),
    Conf(Box<Conf>),
    /// The answer to a save of the settings.
    Saved(bool, String),
    Ended(Ended),
    /// Stop by then, and say so.
    Stop(Instant, Sender<()>),
}

/// How long to wait before asking a server that didn't answer again: this, doubled each time, up to the most.
const ASK_AGAIN: f64 = if cfg!(test) { 0.05 } else { 30.0 };
/// It's asked no more often than this, s, whatever it says.
const ASK_LEAST: u64 = if cfg!(test) { 1 } else { 10 };
const ASK_AGAIN_MOST: f64 = 600.0;
/// Nothing more is picked once this many asks in a row weren't answered: it would only fail.
const CLOSE_AFTER: u32 = 3;
const NOT_ANSWERING: &str = "Radio2Text isn't answering";
/// How long a link to approve the recorder is good for, s.
const LINK_LASTS: u64 = 15 * 60;
/// The most to wait before asking again whether it's approved, when that isn't answered, s.
const CLAIM_AGAIN_MOST: f64 = 120.0;
/// Transmissions remembered, so another site's copy of one isn't sent too.
const REMEMBERED: usize = 200;
/// Of a call's audio, how much may be tones.
const MOST_TONES: f64 = 0.5;
/// Until the server says ([`Quota::limits`]).
const MAX_BYTES: usize = 4 << 20;

pub struct Engine {
    host: Host,
    began: Instant,
    conf: Arc<Conf>,
    api: Arc<Api>,
    store: Store,
    shared: Arc<Mutex<Shared>>,
    queue: CallQueue,
    sampler: Sampler<ConcludedCall>,
    quota: Option<Quota>,
    /// When to ask for the quota next (none: not connected).
    ask_at: Option<f64>,
    unanswered: u32,
    /// When to ask next whether the connection is approved.
    claim_at: f64,
    /// How often in a row that wasn't answered.
    unclaimed: u32,
    /// A key the server said it doesn't know: not used again this run.
    refused: Option<String>,
    /// Said of the connection until it's pressed again (the code ran out).
    lapsed: bool,
    /// The settings last asked to be saved, how often, and when to try again.
    saving: Option<(Map<String, Value>, u32)>,
    /// A save the recorder hasn't answered: the next waits for it.
    unanswered_save: bool,
    /// When to try again what it didn't save (or didn't answer).
    save_at: Option<f64>,
    notices: BTreeMap<&'static str, String>,
    figures: Arc<Mutex<BTreeMap<String, Value>>>,
    sent: u64,
    skipped: BTreeMap<String, u64>,
    uploading: bool,
    unsent: Arc<Unsent>,
    /// The `transmission_id`s picked lately.
    picked: VecDeque<String>,
}

/// Start it. What it's sent, it works in order.
pub fn start(host: Host, conf: Conf, data_dir: &Path) -> (Sender<Msg>, Arc<Mutex<Shared>>) {
    let (to_self, inbox) = channel();
    let store = Store::open(data_dir.join("connection.json"));
    let api = Arc::new(Api::new(&conf.server));
    let conf = Arc::new(conf);
    let key = key_of(&conf, &store, None);
    let shared = Arc::new(Mutex::new(Shared {
        conf: conf.clone(),
        api: api.clone(),
        key,
        gate: None,
        max_bytes: MAX_BYTES,
        identities: Default::default(),
        stop_by: None,
    }));
    let figures = Arc::new(Mutex::new(BTreeMap::new()));
    let opts = QueueOptions { noun: "clip", endpoint: Some("Radio2Text".into()), ..QueueOptions::saved_in(data_dir) };
    let (s, tell, log) = (shared.clone(), to_self.clone(), host.clone());
    // (The queue sends the plugin's metrics; ours go with them.)
    let (unsent, left) = Unsent::open(data_dir.join("unsent.jsonl"), &data_dir.join("queue.jsonl"));
    let unsent = Arc::new(unsent);
    let with_figures = Host::to_writer(WithFigures { host: host.clone(), figures: figures.clone(), unsent: unsent.clone(), line: Vec::new() });
    let queue = CallQueue::start(with_figures, opts, move |call| upload(call, &s, &tell, &log));
    for call in left {
        let _ = queue.push(call);
    }
    let sampler = Sampler::new(conf.config.fill_hours, History::open(data_dir.join("sampled.json")));
    let engine = Engine {
        host,
        began: Instant::now(),
        conf,
        api,
        store,
        shared: shared.clone(),
        queue,
        sampler,
        quota: None,
        ask_at: None,
        unanswered: 0,
        claim_at: 0.0,
        unclaimed: 0,
        refused: None,
        lapsed: false,
        saving: None,
        unanswered_save: false,
        save_at: None,
        notices: BTreeMap::new(),
        figures,
        sent: 0,
        skipped: BTreeMap::new(),
        uploading: false,
        unsent,
        picked: VecDeque::new(),
    };
    std::thread::Builder::new().name("radio2text".into()).spawn(move || engine.run(inbox)).expect("thread");
    (to_self, shared)
}

/// The longest the engine sleeps with nothing to do, s.
const LONGEST_WAIT: f64 = 3600.0;

/// How long to sleep at `now` before the first of the times in `next` (on the same clock), if there's any.
fn wait_for<const N: usize>(now: f64, next: [Option<f64>; N]) -> Duration {
    let wait = next.into_iter().flatten().map(|t| t - now).fold(LONGEST_WAIT, f64::min);
    Duration::from_secs_f64(wait.max(0.0))
}

/// The key to use: one pasted in the settings, else the one it was given by this server.
fn key_of(conf: &Conf, store: &Store, refused: Option<&str>) -> Option<String> {
    let (pasted, s) = (conf.config.site_key.trim(), &store.state);
    let key = if !pasted.is_empty() && !s.has_replaced(pasted) {
        pasted
    } else if s.server == conf.server {
        &s.key
    } else {
        ""
    };
    (is_key(key) && Some(key) != refused).then(|| key.to_string())
}

impl Engine {
    fn now(&self) -> f64 {
        self.began.elapsed().as_secs_f64()
    }

    fn run(mut self, inbox: Receiver<Msg>) {
        self.host.info(self.conf.describe());
        self.settled(true);
        loop {
            self.timers();
            let next = [self.ask_at, self.save_at, self.sampler.next_due(), self.store.state.pairing.is_some().then_some(self.claim_at)];
            let wait = wait_for(self.now(), next);
            match inbox.recv_timeout(wait) {
                Ok(Msg::Stop(by, done)) => {
                    self.stop(by);
                    let _ = done.send(());
                    return;
                }
                Ok(m) => self.take(m),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn take(&mut self, m: Msg) {
        match m {
            Msg::Call(c) => self.call(*c),
            Msg::Connect(reply) => self.connect(reply),
            Msg::Conf(c) => {
                let moved = c.server != self.conf.server;
                self.conf = Arc::new(*c);
                if moved {
                    self.api = Arc::new(Api::new(&self.conf.server));
                }
                self.sampler.fill_hours = self.conf.config.fill_hours;
                // (What's held was picked by the settings before.)
                if let Some(Err(why)) = self.sampler.held().map(|c| self.conf.allows(&c.call).map(|_| ()))
                    && let Some(c) = self.sampler.drop_held()
                {
                    self.skip(&c.path, why);
                }
                self.settled(moved);
            }
            // (What it saved came first, as new settings.) There may be more to save by now.
            Msg::Saved(ok, why) => {
                self.unanswered_save = false;
                if ok {
                    self.save_at = None;
                } else {
                    self.host.debug(format!("settings not saved: {why}"));
                }
                self.fill_in_settings();
            }
            Msg::Ended(e) => self.ended(e),
            Msg::Stop(..) => {}
        }
    }

    fn timers(&mut self) {
        if self.store.state.pairing.is_some() && self.now() >= self.claim_at {
            self.claim();
        }
        if self.ask_at.is_some_and(|t| self.now() >= t) {
            self.ask();
        }
        if self.save_at.is_some_and(|t| self.now() >= t) {
            (self.save_at, self.unanswered_save) = (None, false);
            self.fill_in_settings();
        }
        if let Some(call) = self.sampler.due(self.now()) {
            self.send(call);
        }
    }

    /// The settings or the connection changed: the uploads are told, and Radio2Text is asked with
    /// the key there is now, if it's another (or `anew`).
    fn settled(&mut self, anew: bool) {
        let key = key_of(&self.conf, &self.store, self.refused.as_deref());
        let changed = {
            let mut s = self.shared.lock().unwrap();
            let changed = anew || s.key != key;
            (s.conf, s.api, s.key) = (self.conf.clone(), self.api.clone(), key.clone());
            if changed {
                s.gate = None;
            }
            changed
        };
        if changed {
            (self.quota, self.unanswered) = (None, 0);
            if let Some(c) = self.sampler.forget() {
                self.skip(&c.path, NOT_CONNECTED);
            }
            self.notice("quota", None);
            self.notice("server", None);
            self.ask_at = key.is_some().then(|| self.now());
        }
        self.say_connection();
        let unplaced = self.conf.unplaced().map(|m| (State::Warning, m));
        self.notice("places", unplaced);
        self.fill_in_settings();
    }

    // ---- Connecting

    fn connect(&mut self, reply: Reply) {
        // Pressed again while it waits: the same link.
        let waiting = self.store.state.pairing.clone().filter(|p| p.server == self.conf.server);
        let p = match waiting.map_or_else(|| self.pair(), Ok) {
            Ok(p) => p,
            Err(e) => return reply.fail(format!("Radio2Text didn't answer: {e}")),
        };
        reply.ok(format!(
            "Now approve this recorder. Its code is {}: Radio2Text shows the same one. Press the link in these settings, or open {}",
            p.code, p.url
        ));
        self.lapsed = false;
        self.store.state.pairing = Some(p);
        self.keep();
        self.settled(false);
    }

    fn pair(&mut self) -> Result<Pairing, Failure> {
        let p = self.api.pair_start(&self.conf.recorder)?;
        if !(p.url.starts_with("https://") || p.url.starts_with("http://")) {
            return Err(Failure::Unreachable("its link isn't a web address".into()));
        }
        self.claim_at = self.now() + p.poll_s.clamp(1, 60) as f64;
        self.host.info(format!("waiting for this recorder to be approved at {}", p.url));
        self.unclaimed = 0;
        let until = unix_s() + LINK_LASTS;
        Ok(Pairing { server: self.conf.server.clone(), code: p.code, secret: p.secret, url: p.url, poll_s: p.poll_s.clamp(1, 60), until })
    }

    /// Whether the connection has been approved: the key, if so.
    fn claim(&mut self) {
        let Some(p) = self.store.state.pairing.clone() else { return };
        self.claim_at = self.now() + p.poll_s as f64;
        if p.server != self.conf.server {
            self.store.state.pairing = None;
        } else {
            match self.api.pair_claim(&p.code, &p.secret) {
                Ok(Claim::Waiting) => {
                    self.unclaimed = 0;
                    return;
                }
                Ok(Claim::Paired { key, instance }) if is_key(&key) => {
                    self.host.info(format!("connected to Radio2Text as {} (key {}…)", instance.name, which(&key)));
                    let s = &mut self.store.state;
                    s.replaced = which(self.conf.config.site_key.trim()).into();
                    (s.key, s.server, s.pairing) = (key, p.server, None);
                }
                // The code ran out (or was used).
                Ok(Claim::Paired { .. }) | Err(Failure::Status(400 | 404 | 410, ..)) => {
                    self.lapse();
                }
                // Not reached, for as long as the code was good for (it's asked once more after that).
                Err(_) if unix_s() >= p.until => self.lapse(),
                Err(e) => {
                    self.host.debug(format!("asking whether it's approved: {e}"));
                    self.claim_at = self.now() + (10.0 * 2f64.powi(self.unclaimed.min(10) as i32)).min(CLAIM_AGAIN_MOST);
                    self.unclaimed += 1;
                    return;
                }
            }
        }
        self.keep();
        self.settled(false);
    }

    fn lapse(&mut self) {
        self.host.warn("the link to approve this recorder ran out");
        self.store.state.pairing = None;
        self.lapsed = true;
    }

    fn keep(&self) {
        if let Err(e) = self.store.save() {
            self.host.error(format!("couldn't keep its connection to Radio2Text (it will need connecting again after a restart): {e}"));
        }
    }

    fn say_connection(&mut self) {
        let pasted = self.conf.config.site_key.trim();
        let connected = self.shared.lock().unwrap().key.is_some();
        let said = if let Some(p) = &self.store.state.pairing {
            Some((State::Warning, format!("Approve this recorder on Radio2Text (its code is {}): open {}", p.code, p.url)))
        } else if connected {
            None
        } else if self.refused.is_some() {
            let m = "Radio2Text doesn't know this recorder's key any more (it was replaced, or the instance was removed there). Press Connect to Radio2Text in this plugin's settings";
            Some((State::Error, m.into()))
        } else if !pasted.is_empty() && !self.store.state.has_replaced(pasted) {
            Some((
                State::Error,
                "The instance key isn't one: it's r2t_, then letters and digits. Paste it again, or clear it and press Connect to Radio2Text".into(),
            ))
        } else if self.lapsed {
            Some((State::Warning, "The link to approve this recorder ran out. Press Connect to Radio2Text for another".into()))
        } else {
            Some((State::Warning, "Not connected. Press Connect to Radio2Text in this plugin's settings".into()))
        };
        self.notice("connect", said);
    }

    /// Put on the form what the plugin fills in itself: the systems, how it's connected, and the
    /// link to approve it. (Refused by the recorder, it's tried once more
    /// in a while; the link is in a notice too.)
    fn fill_in_settings(&mut self) {
        if self.unanswered_save {
            return;
        }
        let c = &self.conf.config;
        let text = |s: &str| if s.is_empty() { Value::Null } else { json!(s) };
        let mut m = Map::new();
        let url = self.store.state.pairing.as_ref().map_or("", |p| p.url.as_str());
        if c.connect_url != url {
            m.insert("connectUrl".into(), text(url));
        }
        let code = self.store.state.pairing.as_ref().map_or("", |p| p.code.as_str());
        if c.connect_code != code {
            m.insert("connectCode".into(), text(code));
        }
        let connected = self.shared.lock().unwrap().key.is_some();
        let connection = match &self.quota {
            Some(q) => format!("Connected as {}", q.instance.name),
            // (Not asked yet: as it was.)
            None if connected => c.connection.clone(),
            None => String::new(),
        };
        if c.connection != connection {
            m.insert("connection".into(), text(&connection));
        }
        if c.systems != self.conf.entries {
            m.insert("systems".into(), json!(self.conf.entries));
        }
        if self.store.state.has_replaced(&c.site_key) {
            m.insert("siteKey".into(), Value::Null);
        }
        if m.is_empty() {
            (self.saving, self.save_at) = (None, None);
            return;
        }
        let tries = self.saving.as_ref().filter(|(was, _)| *was == m).map_or(0, |s| s.1);
        if tries == 0 || (tries == 1 && self.save_at.is_none()) {
            self.host.save_settings(&m);
            self.saving = Some((m, tries + 1));
            (self.unanswered_save, self.save_at) = (true, Some(self.now() + 30.0));
        }
    }

    // ---- What's wanted

    fn ask(&mut self) {
        let Some(key) = self.shared.lock().unwrap().key.clone() else {
            self.ask_at = None;
            return;
        };
        match self.api.quota(&key) {
            Ok(q) => {
                self.unanswered = 0;
                self.ask_at = Some(self.now() + q.poll_s.clamp(ASK_LEAST, 3600) as f64);
                self.notice("server", None);
                self.wanted(q);
            }
            Err(Failure::Key) => self.key_refused(key),
            Err(e) => {
                let wait = (ASK_AGAIN * 2f64.powi(self.unanswered.min(10) as i32)).min(ASK_AGAIN_MOST);
                self.unanswered += 1;
                self.ask_at = Some(self.now() + wait);
                self.host.warn(format!("asking Radio2Text what it wants: {e}"));
                self.notice("server", Some((State::Warning, "Radio2Text isn't answering. It's asked again every few minutes".into())));
                if self.unanswered >= CLOSE_AFTER {
                    if let Some(c) = self.sampler.close() {
                        self.skip(&c.path, NOT_ANSWERING);
                    }
                    self.show_figures();
                }
            }
        }
    }

    fn wanted(&mut self, q: Quota) {
        let open = q.slots > 0;
        let mut room = q.room();
        // (Clips on their way there aren't counted yet.)
        room.slots = room.slots.saturating_sub(self.queue.len() as u32);
        {
            let mut s = self.shared.lock().unwrap();
            s.gate = (!open).then(|| reason(&q.reason));
            s.max_bytes = q.limits.max_bytes;
        }
        self.paused(&q.reason, &q.message);
        self.quota = Some(q);
        let now = self.now();
        if let Some(c) = self.sampler.set_room(room, now) {
            self.skip(&c.path, "not wanted any more");
        }
        self.fill_in_settings();
        self.show_figures();
    }

    /// Say why nothing is being sent, in the server's words (`reason` empty: it is).
    fn paused(&mut self, reason: &str, message: &str) {
        // Only a pause is something wrong; a full backlog is how it's meant to be.
        let state = if reason == "suspended" { State::Warning } else { State::Ok };
        self.notice("quota", (!reason.is_empty()).then(|| (state, if message.is_empty() { reason.to_string() } else { message.to_string() })));
    }

    fn key_refused(&mut self, key: String) {
        // (Of an upload sent with a key that's since been replaced: nothing to say.)
        if self.shared.lock().unwrap().key.as_ref() != Some(&key) {
            return;
        }
        self.host.error(format!("Radio2Text doesn't know the key {}…: it needs connecting again", which(&key)));
        self.refused = Some(key);
        self.settled(true);
    }

    fn ended(&mut self, e: Ended) {
        match e {
            Ended::Sent { slots, call } => {
                self.sent += 1;
                self.sampler.history.add(&call);
                self.sampler.slots_left(slots);
            }
            Ended::BadKey(key) => self.key_refused(key),
            Ended::Refused { answer, system, talkgroup } => {
                *self.skipped.entry(reason(&answer.reason).into()).or_default() += 1;
                self.sampler.slots_left(answer.slots);
                let gone = match answer.reason.as_str() {
                    "backlog_full" | "pending" | "suspended" => {
                        self.shared.lock().unwrap().gate = Some(reason(&answer.reason));
                        self.paused(&answer.reason, &answer.message);
                        self.sampler.close()
                    }
                    "talkgroup_full" => self.sampler.talkgroup_full(&system, talkgroup),
                    _ => None,
                };
                if let Some(c) = gone {
                    self.skip(&c.path, "not wanted any more");
                }
            }
        }
        self.show_figures();
    }

    // ---- Calls

    fn call(&mut self, call: ConcludedCall) {
        if let Err(why) = self.fit(&call) {
            return self.skip(&call.path, why);
        }
        let id = &call.call.transmission_id;
        if !id.is_empty() && (self.picked.contains(id) || self.sampler.held().is_some_and(|c| c.call.transmission_id == *id)) {
            return self.skip(&call.path, "another site's copy of a call picked already");
        }
        let Some(sys) = self.conf.system_of(&call.call) else { return };
        match self.sampler.offer(candidate(&call, sys), call) {
            Offer::Send(call) => self.send(call),
            Offer::Held(None) => {}
            Offer::Held(Some(other)) => self.skip(&other.path, NOT_PICKED),
            Offer::Skip(call, why) => {
                // (No room, for the reason the server gave, or for want of an answer.)
                let gate = match why {
                    NO_ROOM if self.unanswered >= CLOSE_AFTER => Some(NOT_ANSWERING),
                    NO_ROOM => self.shared.lock().unwrap().gate,
                    _ => None,
                };
                self.skip(&call.path, gate.unwrap_or(why));
            }
        }
    }

    /// Whether a call is one that may be sent at all, whatever there's room for.
    fn fit(&self, call: &ConcludedCall) -> Result<(), &'static str> {
        let c = &call.call;
        self.conf.allows(c)?;
        if !c.has_audio() {
            return Err("no audio");
        }
        // When it began would be wrong in the dataset, and nobody could tell.
        if c.clock_off {
            return Err("the recorder's clock was off");
        }
        if self.shared.lock().unwrap().key.is_none() {
            return Err(NOT_CONNECTED);
        }
        if let Some(q) = &self.quota {
            let s = c.audio_ms() as f64 / 1000.0;
            if s < q.limits.min_s {
                return Err(reason("too_short"));
            }
            if s > q.limits.max_s {
                return Err(reason("too_long"));
            }
        }
        if tone_share(c) > MOST_TONES { Err("mostly tones") } else { Ok(()) }
    }

    fn send(&mut self, call: ConcludedCall) {
        self.uploading = true;
        if !call.call.transmission_id.is_empty() {
            if self.picked.len() >= REMEMBERED {
                self.picked.pop_front();
            }
            self.picked.push_back(call.call.transmission_id.clone());
        }
        self.unsent.add(&call);
        // (The queue reports on it.)
        let _ = self.queue.push(call);
        self.show_figures();
    }

    fn skip(&mut self, path: &str, why: &str) {
        self.host.call_result(path, Outcome::Skipped, why, "");
        *self.skipped.entry(why.into()).or_default() += 1;
        self.figures.lock().unwrap().insert(format!("skipped, {why}"), json!(self.skipped[why]));
    }

    // ---- Said

    fn notice(&mut self, key: &'static str, said: Option<(State, String)>) {
        match said {
            Some((state, m)) if self.notices.get(key) != Some(&m) => {
                self.host.notice(key, state, m.clone());
                self.notices.insert(key, m);
            }
            None if self.notices.remove(key).is_some() => self.host.clear_notice(key),
            _ => {}
        }
    }

    fn show_figures(&mut self) {
        {
            let mut f = self.figures.lock().unwrap();
            f.insert("clips sent".into(), json!(self.sent));
            if let Some(q) = &self.quota {
                f.insert("waiting for a label".into(), json!(q.waiting));
                f.insert("most waiting".into(), json!(q.cap));
                f.insert("room for".into(), json!(self.sampler.slots()));
            }
            f.extend(self.skipped.iter().map(|(why, n)| (format!("skipped, {why}"), json!(n))));
        }
        // Once there's been an upload, the queue sends these with its own.
        if !self.uploading {
            self.host.metrics(&Metrics { extra: self.figures.lock().unwrap().clone(), ..Default::default() });
        }
    }

    /// The call held goes now, rather than be lost; what can't be sent in time is kept for the next start.
    fn stop(mut self, by: Instant) {
        if let Some(call) = self.sampler.pick(self.now()) {
            self.send(call);
        }
        // Not waited for past `by`: the queue saves nothing until its uploads have ended, however long the
        // server takes. What's left is written down already ([`Unsent`]).
        let (mut queue, left) = (self.queue, by.saturating_duration_since(Instant::now()));
        let (done, stopped) = channel();
        std::thread::spawn(move || {
            queue.shutdown(left);
            let _ = done.send(());
        });
        if stopped.recv_timeout(left).is_err() {
            self.host.info(format!("{} clip(s) still on their way: sent when it next starts", self.unsent.len()));
        }
    }
}

/// What's looked at of a call of `sys` to choose it.
pub fn candidate(call: &ConcludedCall, sys: &Sys) -> Candidate {
    let c = &call.call;
    Candidate {
        system: c.system_id,
        system_name: sys.wire_name.clone(),
        talkgroup: c.talkgroup,
        radios: c.src_list.iter().map(|s| s.src).filter(|u| *u > 0).collect(),
        hour: (started_ms(c).div_euclid(3_600_000) % 24) as u8,
        path: call.path.clone(),
    }
}

/// Now, Unix s.
fn unix_s() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Passes a [`CallQueue`]'s messages on to the recorder, with the plugin's own figures in its
/// metrics: the recorder shows the last metrics sent, whole, so they can't be sent apart.
struct WithFigures {
    host: Host,
    figures: Arc<Mutex<BTreeMap<String, Value>>>,
    unsent: Arc<Unsent>,
    line: Vec<u8>,
}

impl Write for WithFigures {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.line.extend_from_slice(b);
        while let Some(end) = self.line.iter().position(|c| *c == b'\n') {
            let line: Vec<u8> = self.line.drain(..=end).collect();
            match serde_json::from_slice::<PluginMessage>(&line) {
                Ok(PluginMessage::Metrics(mut m)) => {
                    m.extra = self.figures.lock().unwrap().clone();
                    self.host.metrics(&m);
                }
                Ok(m) => {
                    self.host.send(&m);
                    if let PluginMessage::CallResult { path, .. } = &m {
                        self.unsent.done(path);
                    }
                }
                Err(e) => self.host.warn(format!("a message that can't be passed on: {e}")),
            }
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_sleeps_however_long_its_been_running() {
        let s = |now, next| wait_for(now, next).as_secs_f64();
        for now in [0.0, 3599.0, 3600.0, 3601.0, 1e6] {
            assert_eq!(s(now, [None, None]), LONGEST_WAIT, "nothing to do, at {now}");
            assert_eq!(s(now, [Some(now + 60.0), Some(now + 300.0)]), 60.0, "the first, at {now}");
            assert_eq!(s(now, [Some(now + 9000.0), None]), LONGEST_WAIT, "far off, at {now}");
            assert_eq!(s(now, [Some(now - 1.0), None]), 0.0, "due already, at {now}");
        }
    }
}
