//! Radio2Text — a Trunk Recorder Pro plugin that sends a varied sample of a recorder's calls to
//! [Radio2Text](https://radio2text.com), an open speech-to-text dataset for public safety radio.

mod api;
mod audio;
mod engine;
mod meta;
mod place;
mod sample;
mod settings;
mod store;
#[cfg(test)]
mod tests;
mod unsent;
mod upload;

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use trunk_recorder_plugin::{Action, ConcludedCall, Host, Manifest, NoConfig, Plugin, Reply, Report, Setup, Status, Topic, format};

use engine::Msg;
use meta::Identity;
use settings::{CONNECT, Conf, Config};
use upload::Shared;

struct Radio2Text {
    host: Host,
    engine: Sender<Msg>,
    shared: Arc<Mutex<Shared>>,
}

impl Plugin for Radio2Text {
    type Config = Config;
    /// Each system's settings are in the plugin's own: see [`settings`].
    type SystemConfig = NoConfig;

    fn manifest() -> Manifest {
        Manifest {
            name: "Radio2Text".into(),
            // (Status: for what each system says it is, its WACN and System ID.)
            subscribe: vec![Topic::CallConcluded, Topic::Status],
            // (The WAV even when it isn't kept: what's sent is lossless.)
            audio_formats: vec![format::WAV.into(), format::FRAMES.into()],
            // Its settings change while it runs: a link to press can be put on the form.
            live_settings: true,
            ..trunk_recorder_plugin::manifest!()
        }
    }

    fn start(host: Host, setup: Setup<Config, NoConfig>) -> Result<Self, String> {
        let data_dir = setup.data_dir.clone();
        let (engine, shared) = engine::start(host.clone(), Conf::of(setup)?, &data_dir);
        Ok(Radio2Text { host, engine, shared })
    }

    fn call_concluded(&mut self, call: ConcludedCall) -> Report {
        // (Not taken: its thread is gone.)
        match self.engine.send(Msg::Call(Box::new(call))) {
            Ok(()) => Report::Later,
            Err(_) => Report::failed("the plugin stopped working"),
        }
    }

    fn status(&mut self, s: Status) {
        let ids = &mut self.shared.lock().unwrap().identities;
        for site in s.systems {
            let (id, i) = (site.scope.system_id, site.scope.identity);
            let known = Identity { wacn: i.wacn.map_or(String::new(), |w| format!("{w:05X}")), sys_id: i.sys_id.map_or(String::new(), |s| format!("{s:03X}")) };
            if known != Identity::default() {
                ids.insert(id, known);
            }
        }
    }

    fn action(&mut self, a: Action, reply: Reply) {
        if a.action == CONNECT {
            // (Dropped unsent, the reply says there was no answer.)
            let _ = self.engine.send(Msg::Connect(reply));
        } else {
            reply.fail("This plugin has no such action");
        }
    }

    fn settings(&mut self, setup: Setup<Config, NoConfig>) -> Result<(), String> {
        let _ = self.engine.send(Msg::Conf(Box::new(Conf::of(setup)?)));
        Ok(())
    }

    fn settings_saved(&mut self, _request: u64, ok: bool, message: String) {
        let _ = self.engine.send(Msg::Saved(ok, message));
    }

    fn shutdown(&mut self, grace: Duration) {
        let (done, stopped) = channel();
        let by = Instant::now() + grace.mul_f64(0.9);
        // (Said here, not by the engine, which may be waiting for an answer: uploads begun from now on are short.)
        self.shared.lock().unwrap().stop_by = Some(by);
        let _ = self.engine.send(Msg::Stop(by, done));
        if stopped.recv_timeout(grace).is_err() {
            self.host.warn("stopped before it was done");
        }
    }
}

fn main() {
    trunk_recorder_plugin::run::<Radio2Text>();
}
