//! The calls handed to the upload queue and not reported on yet, written down as they come and go.
//! The queue saves its own as it stops, but only once its uploads have ended: with a server that hangs
//! the recorder doesn't wait for that, and with a crash nothing does.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use trunk_recorder_plugin::ConcludedCall;

use crate::store::write_private;

pub struct Unsent {
    file: PathBuf,
    /// By path.
    calls: Mutex<BTreeMap<String, ConcludedCall>>,
}

impl Unsent {
    /// What the last run left, and those of it that the queue didn't save itself (in `queue`, its file,
    /// which it takes as it starts): they're to be given to it.
    pub fn open(file: PathBuf, queue: &Path) -> (Unsent, Vec<ConcludedCall>) {
        let mut calls: BTreeMap<_, _> = read(queue).map(|c| (c.path.clone(), c)).collect();
        let left: Vec<_> = read(&file).filter(|c| !calls.contains_key(&c.path)).collect();
        calls.extend(left.iter().map(|c| (c.path.clone(), c.clone())));
        let unsent = Unsent { file, calls: Mutex::default() };
        // (The queue removes its file as it starts.)
        unsent.save(&calls);
        *unsent.calls.lock().unwrap() = calls;
        (unsent, left)
    }

    pub fn add(&self, call: &ConcludedCall) {
        let mut calls = self.calls.lock().unwrap();
        calls.insert(call.path.clone(), call.clone());
        self.save(&calls);
    }

    /// The call at `path` was reported on.
    pub fn done(&self, path: &str) {
        let mut calls = self.calls.lock().unwrap();
        if calls.remove(path).is_some() {
            self.save(&calls);
        }
    }

    pub fn len(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    fn save(&self, calls: &BTreeMap<String, ConcludedCall>) {
        let lines: String = calls.values().filter_map(|c| serde_json::to_string(c).ok()).map(|l| l + "\n").collect();
        // (Not saved: only what's on its way as the recorder stops is lost by it.)
        let _ = write_private(&self.file, lines.as_bytes());
    }
}

/// The calls in `file` that still have their audio, as the queue reads its own.
fn read(file: &Path) -> impl Iterator<Item = ConcludedCall> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let calls: Vec<ConcludedCall> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    calls.into_iter().filter(|c| c.files.wav.exists() || c.files.m4a.as_ref().is_some_and(|m| m.exists()))
}
