//! Which calls to send: a sample, not a mirror.
//!
//! Radio2Text says how many more clips it has room for (`slots`), and how many of each talkgroup's
//! are waiting for a label. The room is filled slowly, one clip at a time:
//!
//! - Time is cut into windows, and each sends one call. A window is as long as it takes to fill
//!   the room over the hours the user chose (12 by default): with 50 slots, a clip every 14
//!   minutes or so. That's what spreads the sample over the day. As room runs out the windows get
//!   longer, though never over half an hour: the chosen call's files have to be there still.
//!   The first of all is a minute, but not each one after there was no room: a full instance has room
//!   for one more as each clip is labeled, and would send whatever was on the air just then.
//! - Through a window the best call so far is held, and each that ends is compared with it: the
//!   talkgroup with fewest clips waiting wins, then the one sent from least before, then the call
//!   whose least-sent radio has been sent least, then the talkgroup less sent from at this hour of
//!   the day. What's still equal is settled by a hash of the call's path, so that it isn't always
//!   the first to arrive. No dice are thrown: the same calls give the same sample.
//! - A talkgroup with as many waiting as one may have isn't considered at all.
//!
//! What was sent before is counted in a file ([`History`]), so a restart doesn't start over.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::store::write_private;

/// The first window's length, s, the first time there's room: a new user sees a clip go soon.
const FIRST_WINDOW: f64 = 60.0;
const SHORTEST_WINDOW: f64 = 60.0;
const LONGEST_WINDOW: f64 = 1800.0;

pub const NOT_PICKED: &str = "not picked for the sample";
pub const NO_ROOM: &str = "no room for more clips just now";
pub const TALKGROUP_FULL: &str = "enough clips from its talkgroup waiting";
pub const NO_QUOTA: &str = "Radio2Text hasn't said what it wants yet";

/// How many clips were sent, by talkgroup, by radio, and by talkgroup and hour of the day.
#[derive(Default)]
pub struct History {
    counts: Counts,
    file: Option<PathBuf>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Counts {
    talkgroups: BTreeMap<String, u32>,
    radios: BTreeMap<String, u32>,
    hours: BTreeMap<String, u32>,
}

/// Radios remembered before the counts are halved (and those at nothing forgotten).
const MOST: usize = 20_000;

impl History {
    /// The counts kept in `file` (none yet, or not readable: from nothing).
    pub fn open(file: PathBuf) -> History {
        let counts = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        History { counts, file: Some(file) }
    }

    pub fn add(&mut self, c: &Candidate) {
        let add = |m: &mut BTreeMap<String, u32>, k: String| *m.entry(k).or_default() += 1;
        add(&mut self.counts.talkgroups, c.talkgroup_key());
        add(&mut self.counts.hours, c.hour_key());
        for u in &c.radios {
            add(&mut self.counts.radios, format!("{}/{u}", c.system));
        }
        for m in [&mut self.counts.talkgroups, &mut self.counts.radios, &mut self.counts.hours] {
            if m.len() > MOST {
                m.retain(|_, n| {
                    *n /= 2;
                    *n > 0
                });
            }
        }
        if let Some(f) = &self.file {
            // (Not saved: the sample is only a little less even after a restart.)
            let _ = write_private(f, &serde_json::to_vec(&self.counts).unwrap_or_default());
        }
    }
}

/// What's looked at of a call to choose it.
#[derive(Clone, Debug, Default)]
pub struct Candidate {
    /// The system's id in the recorder, and its name at Radio2Text.
    pub system: u32,
    pub system_name: String,
    pub talkgroup: u32,
    /// The radios heard on it.
    pub radios: Vec<i64>,
    /// The hour of the day it began, 0 to 23.
    pub hour: u8,
    pub path: String,
}

impl Candidate {
    fn talkgroup_key(&self) -> String {
        format!("{}/{}", self.system, self.talkgroup)
    }
    fn hour_key(&self) -> String {
        format!("{}/{}@{}", self.system, self.talkgroup, self.hour)
    }
}

/// What Radio2Text last said there's room for.
#[derive(Clone, Debug, Default)]
pub struct Room {
    pub slots: u32,
    pub per_talkgroup: u32,
    /// Clips waiting, by system name and talkgroup.
    pub waiting: BTreeMap<(String, u32), u32>,
}

/// What becomes of a call offered.
#[derive(Debug, PartialEq)]
pub enum Offer<T> {
    Send(T),
    /// Held for now; the one it replaced, if any, wasn't picked.
    Held(Option<T>),
    /// Not wanted, and why.
    Skip(T, &'static str),
}

/// Chooses the calls to send. `T`: what comes with a call. Times are seconds on any one clock.
pub struct Sampler<T> {
    /// Hours to fill the room over (0: send whatever there's room for as it comes).
    pub fill_hours: f64,
    pub history: History,
    room: Option<Room>,
    /// There's been room already, on this account.
    opened: bool,
    window_ends: f64,
    held: Option<(Candidate, T)>,
}

impl<T> Sampler<T> {
    pub fn new(fill_hours: f64, history: History) -> Sampler<T> {
        Sampler { fill_hours, history, room: None, opened: false, window_ends: 0.0, held: None }
    }

    /// New word of what there's room for. Gives back the call held if there's no longer room for it.
    #[must_use]
    pub fn set_room(&mut self, room: Room, now: f64) -> Option<T> {
        let had = self.room.as_ref().is_some_and(|r| r.slots > 0);
        self.room = Some(room);
        if had {
            // (More room shortens the window that's running; less leaves it.)
            self.window_ends = self.window_ends.min(now + self.window());
        } else if self.slots() > Some(0) {
            self.window_ends = now + if self.opened { self.window() } else { FIRST_WINDOW };
            self.opened = true;
        }
        self.let_go()
    }

    /// Nothing more is wanted until there's new word.
    #[must_use]
    pub fn close(&mut self) -> Option<T> {
        if let Some(r) = &mut self.room {
            r.slots = 0;
        }
        self.drop_held()
    }

    /// The call held for this window.
    pub fn held(&self) -> Option<&T> {
        self.held.as_ref().map(|h| &h.1)
    }

    /// The call held isn't to be sent after all.
    #[must_use]
    pub fn drop_held(&mut self) -> Option<T> {
        self.held.take().map(|h| h.1)
    }

    /// Nothing is known of what's wanted (another account, another server).
    #[must_use]
    pub fn forget(&mut self) -> Option<T> {
        (self.room, self.opened) = (None, false);
        self.drop_held()
    }

    /// No more of a talkgroup is wanted for now.
    #[must_use]
    pub fn talkgroup_full(&mut self, system: &str, talkgroup: u32) -> Option<T> {
        if let Some(r) = &mut self.room {
            r.waiting.insert((system.into(), talkgroup), r.per_talkgroup);
        }
        self.let_go()
    }

    /// The server says how many slots are left (which may count clips it was sent since, or not yet).
    pub fn slots_left(&mut self, slots: u32) {
        if let Some(r) = &mut self.room {
            r.slots = r.slots.min(slots);
        }
    }

    pub fn slots(&self) -> Option<u32> {
        self.room.as_ref().map(|r| r.slots)
    }

    /// A call that could be sent.
    pub fn offer(&mut self, c: Candidate, call: T) -> Offer<T> {
        if let Err(why) = self.wanted(&c) {
            return Offer::Skip(call, why);
        }
        if self.fill_hours <= 0.0 {
            self.sent(&c);
            return Offer::Send(call);
        }
        if self.held.as_ref().is_some_and(|(best, _)| self.rank(best) <= self.rank(&c)) {
            return Offer::Skip(call, NOT_PICKED);
        }
        Offer::Held(self.held.replace((c, call)).map(|h| h.1))
    }

    /// When to call [`Self::due`] next.
    pub fn next_due(&self) -> Option<f64> {
        self.held.as_ref().map(|_| self.window_ends)
    }

    /// The window's call, when the window is over.
    pub fn due(&mut self, now: f64) -> Option<T> {
        if now < self.window_ends { None } else { self.pick(now) }
    }

    /// The call held, whether or not the window is over (the recorder is stopping).
    pub fn pick(&mut self, now: f64) -> Option<T> {
        let (c, call) = self.held.take()?;
        self.sent(&c);
        self.window_ends = now + self.window();
        Some(call)
    }

    fn wanted(&self, c: &Candidate) -> Result<(), &'static str> {
        let r = self.room.as_ref().ok_or(NO_QUOTA)?;
        if r.slots == 0 {
            Err(NO_ROOM)
        } else if self.waiting(c) >= r.per_talkgroup {
            Err(TALKGROUP_FULL)
        } else {
            Ok(())
        }
    }

    /// The call held, if it isn't wanted any more.
    fn let_go(&mut self) -> Option<T> {
        let gone = self.held.as_ref().is_some_and(|(c, _)| self.wanted(c).is_err());
        if gone { self.drop_held() } else { None }
    }

    fn waiting(&self, c: &Candidate) -> u32 {
        self.room.as_ref().and_then(|r| r.waiting.get(&(c.system_name.clone(), c.talkgroup))).copied().unwrap_or(0)
    }

    /// A call's place: the lowest is sent.
    fn rank(&self, c: &Candidate) -> (u32, u32, u32, u32, u64) {
        let h = &self.history.counts;
        let of = |m: &BTreeMap<String, u32>, k: &str| m.get(k).copied().unwrap_or(0);
        // (With no radio known, as if it had been sent once: a radio not heard before is worth more.)
        let radio = c.radios.iter().map(|u| of(&h.radios, &format!("{}/{u}", c.system))).min().unwrap_or(1);
        (self.waiting(c), of(&h.talkgroups, &c.talkgroup_key()), radio, of(&h.hours, &c.hour_key()), fnv(&c.path))
    }

    /// One is on its way. (It counts as sent, in [`History`], once it's been taken.)
    fn sent(&mut self, c: &Candidate) {
        if let Some(r) = &mut self.room {
            r.slots = r.slots.saturating_sub(1);
            *r.waiting.entry((c.system_name.clone(), c.talkgroup)).or_default() += 1;
        }
    }

    fn window(&self) -> f64 {
        let slots = self.slots().unwrap_or(0).max(1);
        (self.fill_hours * 3600.0 / slots as f64).clamp(SHORTEST_WINDOW, LONGEST_WINDOW)
    }
}

/// FNV-1a: the same everywhere and always, which `std`'s hasher doesn't promise.
fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(tg: u32, radio: i64, n: u32) -> Candidate {
        Candidate { system: 1, system_name: "county".into(), talkgroup: tg, radios: vec![radio], hour: 9, path: format!("county/{tg}-{n}") }
    }
    fn room(slots: u32) -> Room {
        Room { slots, per_talkgroup: 10, waiting: BTreeMap::new() }
    }
    fn sampler(slots: u32) -> Sampler<u32> {
        let mut s = Sampler::new(12.0, History::default());
        assert_eq!(s.set_room(room(slots), 0.0), None);
        s
    }

    #[test]
    fn nothing_is_sent_before_theres_word_or_room() {
        let mut s = Sampler::new(12.0, History::default());
        assert_eq!(s.offer(call(1, 1, 1), 1), Offer::Skip(1, NO_QUOTA));
        assert_eq!(s.set_room(room(0), 0.0), None);
        assert_eq!(s.offer(call(1, 1, 1), 1), Offer::Skip(1, NO_ROOM));
    }

    #[test]
    fn a_window_sends_one_call_from_the_talkgroup_with_fewest_waiting() {
        let mut s = sampler(50);
        let mut r = room(50);
        r.waiting = [(("county".into(), 1), 4), (("county".into(), 2), 1), (("county".into(), 3), 10)].into();
        assert_eq!(s.set_room(r, 0.0), None);
        assert_eq!(s.offer(call(1, 1, 1), 1), Offer::Held(None));
        assert_eq!(s.offer(call(3, 1, 1), 3), Offer::Skip(3, TALKGROUP_FULL));
        assert_eq!(s.offer(call(2, 1, 1), 2), Offer::Held(Some(1)), "the better one takes its place");
        assert_eq!(s.offer(call(1, 9, 2), 4), Offer::Skip(4, NOT_PICKED));
        assert_eq!((s.due(59.0), s.next_due()), (None, Some(60.0)));
        assert_eq!(s.due(60.0), Some(2));
        assert_eq!(s.slots(), Some(49));
        // The next window: 12 hours over 49 slots.
        assert_eq!(s.offer(call(5, 1, 1), 5), Offer::Held(None));
        assert_eq!(s.due(60.0 + 880.0), None);
        assert_eq!(s.due(60.0 + 882.0), Some(5));
    }

    /// A full instance has room for one more each time a clip is labeled: those windows aren't a minute.
    #[test]
    fn room_again_is_a_whole_window() {
        let mut s = sampler(1);
        assert_eq!(s.offer(call(1, 1, 1), 1), Offer::Held(None));
        assert_eq!(s.due(60.0), Some(1));
        assert_eq!(s.set_room(room(0), 300.0), None);
        assert_eq!(s.set_room(room(1), 600.0), None);
        assert_eq!(s.offer(call(1, 1, 2), 2), Offer::Held(None));
        assert_eq!(s.set_room(room(1), 660.0), None);
        assert_eq!((s.due(2399.0), s.due(2400.0)), (None, Some(2)));
        // Another account: its first goes soon.
        assert_eq!(s.forget(), None);
        assert_eq!(s.set_room(room(0), 3000.0), None);
        assert_eq!(s.set_room(room(1), 4000.0), None);
        assert_eq!(s.offer(call(1, 1, 3), 3), Offer::Held(None));
        assert_eq!(s.due(4060.0), Some(3));
    }

    #[test]
    fn then_the_least_sent_talkgroup_then_the_least_sent_radio() {
        let mut s = sampler(50);
        s.history.add(&call(1, 7, 0));
        // (Labeled since: none are waiting from either, but 1 has been sent from.)
        assert_eq!(s.offer(call(1, 8, 1), 1), Offer::Held(None));
        assert_eq!(s.offer(call(2, 7, 1), 2), Offer::Held(Some(1)));
        assert_eq!(s.offer(call(2, 8, 2), 3), Offer::Held(Some(2)), "a radio not sent before");
    }

    /// A day of a dispatch channel that never stops, and four others heard now and then.
    #[test]
    fn a_busy_talkgroup_isnt_the_sample() {
        let run = || {
            let mut s = sampler(50);
            let (mut sent, mut at) = (Vec::new(), Vec::new());
            for minute in 0..24 * 60u32 {
                let now = minute as f64 * 60.0;
                let quiet = 2 + (minute / 7) % 4;
                for tg in [Some(1), Some(1), (minute % 7 == 0).then_some(quiet)].into_iter().flatten() {
                    let mut c = call(tg, (minute % 23) as i64, minute * 10 + tg);
                    c.hour = (minute / 60) as u8;
                    let _ = s.offer(c, tg);
                }
                if let Some(tg) = s.due(now) {
                    sent.push(tg);
                    at.push(minute / 60);
                }
            }
            (sent, at)
        };
        let (sent, at) = run();
        let of = |tg: u32| sent.iter().filter(|t| **t == tg).count();
        assert!(of(1) <= 10 && (2..=5).all(|tg| of(tg) >= 5), "{sent:?}");
        at.iter().take(20).for_each(|h| assert!(*h < 12));
        assert!((0..12).all(|h| at.contains(&h)), "every hour of the first twelve: {at:?}");
        assert_eq!(run().0, sent, "the same calls, the same sample");
    }

    #[test]
    fn what_was_held_is_given_back_when_its_not_wanted() {
        let mut s = sampler(5);
        assert_eq!(s.offer(call(1, 1, 1), 1), Offer::Held(None));
        assert_eq!(s.talkgroup_full("county", 2), None);
        assert_eq!(s.talkgroup_full("county", 1), Some(1));
        assert_eq!(s.offer(call(2, 1, 1), 2), Offer::Skip(2, TALKGROUP_FULL));
        assert_eq!(s.offer(call(3, 1, 1), 3), Offer::Held(None));
        assert_eq!(s.close(), Some(3));
        assert_eq!(s.offer(call(3, 1, 1), 3), Offer::Skip(3, NO_ROOM));
        assert_eq!(s.set_room(room(1), 100.0), None);
        assert_eq!(s.offer(call(3, 1, 1), 3), Offer::Held(None));
        assert_eq!(s.set_room(room(0), 110.0), Some(3));
    }

    #[test]
    fn with_no_hours_to_fill_over_calls_go_as_they_come_while_theres_room() {
        let mut s = sampler(3);
        s.fill_hours = 0.0;
        let mut r = room(3);
        r.per_talkgroup = 2;
        assert_eq!(s.set_room(r, 0.0), None);
        assert_eq!(s.offer(call(1, 1, 1), 1), Offer::Send(1));
        assert_eq!(s.offer(call(1, 1, 2), 2), Offer::Send(2));
        assert_eq!(s.offer(call(1, 1, 3), 3), Offer::Skip(3, TALKGROUP_FULL));
        assert_eq!(s.offer(call(2, 1, 1), 4), Offer::Send(4));
        assert_eq!(s.offer(call(3, 1, 1), 5), Offer::Skip(5, NO_ROOM));
    }

    #[test]
    fn what_was_sent_is_remembered() {
        let file = trunk_recorder_plugin::testing::temp_dir("r2t-history").join("sent.json");
        History::open(file.clone()).add(&call(1, 7, 0));
        let h = History::open(file);
        assert_eq!((h.counts.talkgroups["1/1"], h.counts.radios["1/7"], h.counts.hours["1/1@9"]), (1, 1, 1));
    }
}
