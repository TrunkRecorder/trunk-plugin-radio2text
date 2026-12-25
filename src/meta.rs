//! A call's details as radio2text takes them (its docs/intake.md, "A clip"): the recorder's
//! record, and only what's named there. Where a radio was is never among it.

use serde_json::{Map, Value, json};
use trunk_recorder_plugin::{CallRecord, SystemKind};

use crate::settings::Sys;

/// What a system's control channel says it is, in hex as people write it (empty: not said).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Identity {
    pub wacn: String,
    pub sys_id: String,
}

/// The `meta` part. What isn't known is left out, not sent as zero.
pub fn meta(c: &CallRecord, sys: &Sys, identity: Option<&Identity>, leveled: bool) -> Value {
    let digital = is_digital(c);
    let identity = identity.cloned().unwrap_or_default();
    let mut m = Map::new();
    m.insert(
        "system".into(),
        filled([
            ("shortName", &sys.wire_name),
            ("name", &sys.name),
            ("type", &kind_name(sys.kind)),
            ("wacn", &identity.wacn),
            ("sysId", &identity.sys_id),
            ("nac", &c.nac),
            ("state", &sys.state),
            ("county", &sys.county),
        ]),
    );
    let mut tg = filled([
        ("alpha", &c.talkgroup_tag),
        ("description", &c.talkgroup_description),
        ("tag", &c.talkgroup_group_tag),
        ("category", &c.talkgroup_group),
        ("domain", &domain_of(c).unwrap_or(sys.domain).to_string()),
    ]);
    tg["number"] = json!(c.talkgroup);
    m.insert("talkgroup".into(), tg);
    m.insert("startedAt".into(), json!(started_ms(c)));
    m.insert("audioType".into(), json!(if digital { "digital" } else { "analog" }));
    m.insert("encrypted".into(), json!(c.encrypted));
    m.insert("loudnessLeveled".into(), json!(leveled));
    if c.freq > 0 {
        m.insert("freqHz".into(), json!(c.freq));
    }
    if !c.voice_mode.is_empty() {
        m.insert("voiceMode".into(), json!(c.voice_mode));
    }
    for (k, v) in [("signal", c.signal), ("noise", c.noise), ("snr", c.snr), ("cleanVoicePct", c.clean_voice_pct)] {
        if let Some(v) = v {
            m.insert(k.into(), json!(v));
        }
    }
    // An analog call has no voice frames to count errors in.
    if digital && !c.freq_list.is_empty() {
        m.insert("errorCount".into(), json!(c.error_count()));
    }
    if digital && !c.error_list.is_empty() {
        m.insert("frames".into(), json!(c.error_list.iter().map(|e| e.frames).sum::<u64>()));
        m.insert("badFrames".into(), json!(c.error_list.iter().map(|e| e.bad_frames).sum::<u64>()));
    }
    // Field by field: a `SrcEntry` has the radio's position too (`lat`, `lon`), which isn't to be sent.
    let sources: Vec<Value> = c
        .src_list
        .iter()
        .map(|s| {
            let tag = if s.tag.is_empty() { &s.tag_ota } else { &s.tag };
            json!({ "unit": s.src, "tag": tag, "pos": s.pos })
        })
        .collect();
    m.insert("sources".into(), sources.into());
    Value::Object(m)
}

/// An object of those that aren't empty.
fn filled<const N: usize>(fields: [(&str, &String); N]) -> Value {
    Value::Object(fields.into_iter().filter(|(_, v)| !v.trim().is_empty()).map(|(k, v)| (k.to_string(), json!(v.trim()))).collect())
}

/// A kind as the recorder names it ("p25").
fn kind_name(k: SystemKind) -> String {
    serde_json::to_value(k).ok().and_then(|v| v.as_str().map(String::from)).filter(|k| k != "other").unwrap_or_default()
}

pub fn started_ms(c: &CallRecord) -> i64 {
    if c.start_time_ms > 0 { c.start_time_ms } else { c.start_time * 1000 }
}

/// ("digital", "digital tdma" or "analog".)
fn is_digital(c: &CallRecord) -> bool {
    c.audio_type.starts_with("digital")
}

/// Which vocabulary a talkgroup's traffic uses, from how it's named: radio2text's own reading
/// (`domainOf` in its scripts/import-local.ts), to be kept the same. None: its name doesn't say.
pub fn domain_of(c: &CallRecord) -> Option<&'static str> {
    // The most particular name that says: the talkgroup's own tag ("Fire Dispatch") before the group it's
    // filed under ("Fire/EMS Copy"), which is often several services at once. (As radio2text's own import.)
    for name in [&c.talkgroup_group_tag, &c.talkgroup_description, &c.talkgroup_tag, &c.talkgroup_group] {
        let text = name.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
        let word = |w: &str| text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|t| t == w);
        if word("ems") || has(&["medic", "ambulance", "hospital"]) {
            return Some("ems");
        } else if has(&["fire"]) {
            return Some("fire");
        } else if word("pd") || has(&["police", "law", "sheriff", "patrol"]) {
            return Some("police");
        } else if word("bus") || has(&["transit", "metro", "rail"]) {
            return Some("transit");
        }
    }
    if c.voice_mode == "am" || (118_000_000..137_000_000).contains(&c.freq) { Some("aviation") } else { None }
}

/// How much of the call's audio is tones the recorder named (pages, alerts, digits), 0 to 1.
pub fn tone_share(c: &CallRecord) -> f64 {
    let len = c.audio_ms() as f64 / 1000.0;
    if len <= 0.0 {
        return 0.0;
    }
    // A pattern is made of tones that may be listed too: time under either, counted once.
    let mut spans: Vec<(f64, f64)> = c.tones.iter().map(|t| (t.pos, t.pos + t.len)).chain(c.tone_patterns.iter().map(|t| (t.pos, t.pos + t.len))).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut total, mut end) = (0.0, 0.0f64);
    for (from, to) in spans {
        total += (to - from.max(end)).max(0.0);
        end = end.max(to);
    }
    total / len
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(tag: &str, group: &str, description: &str, alpha: &str) -> CallRecord {
        CallRecord {
            talkgroup_group_tag: tag.into(),
            talkgroup_group: group.into(),
            talkgroup_description: description.into(),
            talkgroup_tag: alpha.into(),
            ..Default::default()
        }
    }

    #[test]
    fn domains() {
        let of = |c: &CallRecord| domain_of(c);
        assert_eq!(of(&named("Fire Dispatch", "Fire/EMS Copy", "", "")), Some("fire"), "its own tag says, before its group");
        assert_eq!(of(&named("", "Fire/EMS Copy", "", "")), Some("ems"));
        assert_eq!(of(&named("Fire Dispatch", "", "", "01 DISP")), Some("fire"));
        assert_eq!(of(&named("Law Tac", "", "", "")), Some("police"));
        assert_eq!(of(&named("", "", "", "4 PD DISP")), Some("police"));
        assert_eq!(of(&named("", "", "Bus Operations", "")), Some("transit"));
        assert_eq!(of(&named("", "", "Business", "SYSTEMS")), None, "whole words: not a bus, not EMS");
        assert_eq!(of(&CallRecord { voice_mode: "am".into(), ..Default::default() }), Some("aviation"));
        assert_eq!(of(&CallRecord { freq: 121_500_000, ..Default::default() }), Some("aviation"));
        assert_eq!(of(&CallRecord::default()), None);
    }

    #[test]
    fn tones_are_counted_once() {
        let tone = |pos: f64, len: f64| trunk_recorder_plugin::ToneEntry { pos, len, ..Default::default() };
        let mut c = CallRecord { call_length_ms: 10_000, ..Default::default() };
        assert_eq!(tone_share(&c), 0.0);
        c.tones = vec![tone(1.0, 3.0), tone(0.0, 1.0), tone(2.0, 1.0)];
        c.tone_patterns = vec![trunk_recorder_plugin::TonePattern { pos: 0.0, len: 4.0, ..Default::default() }];
        assert!((tone_share(&c) - 0.4).abs() < 1e-9);
    }
}
