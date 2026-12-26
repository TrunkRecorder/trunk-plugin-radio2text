//! The settings, as the form has them, and what they come to.
//!
//! The systems are a list in the plugin's own settings, which the plugin fills in with the
//! recorder's systems and the user sets up (`x-fixed`), rather than settings on each system's card
//! (`SystemConfig`): the recorder saves a plugin's settings for it (`Host::save_settings`) only
//! while no system has any of its own for it, and that's how the link to approve the recorder, a
//! button to press, gets on the form.

use std::collections::HashMap;
use std::net::IpAddr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use trunk_recorder_plugin::{CallRecord, NoConfig, Setup, SystemKind, TalkgroupFilter, Talkgroups};

use crate::place::place;

pub const DEFAULT_SERVER: &str = "https://radio2text.com";

/// The Connect button's id.
pub const CONNECT: &str = "connect";

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
#[schemars(extend("x-actions" = [{ "id": "connect", "label": "Connect to Radio2Text", "hint": "Get a link that connects this recorder to your Radio2Text account", "x-enabled-when": { "connection": "" } }]))]
pub struct Config {
    /// Connection
    #[schemars(extend("readOnly" = true, "x-when" = { "connection": { "not": "" } }))]
    pub connection: String,
    /// Code to look for
    ///
    /// Radio2Text shows a code when you approve. Say yes only if it's this one.
    #[schemars(extend("readOnly" = true, "x-callout" = true, "x-when" = { "connectCode": { "not": "" } }))]
    pub connect_code: String,
    /// Approve this recorder
    ///
    /// Open it, sign in to Radio2Text, check the code and say yes. It works for 15 minutes.
    #[schemars(url, extend("readOnly" = true, "x-open" = "Approve on Radio2Text", "x-when" = { "connectUrl": { "not": "" } }))]
    pub connect_url: String,
    /// Systems
    ///
    /// Press Edit beside each one and set its State · one with no state isn't sent from. To stop sending from a system, turn it off for this plugin under Systems, below.
    #[schemars(extend("x-fixed" = true))]
    pub systems: Vec<SystemEntry>,
    /// Spread clips over, hours
    ///
    /// How long to take to fill the room Radio2Text has · 0: send calls as they come
    #[schemars(range(min = 0.0, max = 72.0), extend("x-advanced" = true))]
    pub fill_hours: f64,
    /// Loudness is evened out
    ///
    /// Leave on unless you turned off the recorder's Normalize audio
    #[schemars(extend("x-advanced" = true))]
    pub loudness_leveled: bool,
    /// Instance key
    ///
    /// Only if you can't use Connect · from radio2text.com/contribute
    #[schemars(extend("x-secret" = true, "x-advanced" = true))]
    pub site_key: String,
    /// Server
    ///
    /// Only for testing against another Radio2Text
    #[schemars(url, extend("x-advanced" = true))]
    pub server: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            connection: String::new(),
            connect_code: String::new(),
            connect_url: String::new(),
            systems: Vec::new(),
            fill_hours: 12.0,
            loudness_leveled: true,
            site_key: String::new(),
            server: DEFAULT_SERVER.into(),
        }
    }
}

/// What to call the recorder: its own name, else this copy of the plugin's, else its systems'.
fn called(recorder: &str, copy: &str, systems: &[&str]) -> String {
    let name = [recorder.trim(), copy.trim()].into_iter().find(|n| !n.is_empty()).map_or_else(|| systems.join(", "), String::from);
    if name.chars().count() < 2 { "Trunk Recorder Pro".into() } else { name.chars().take(60).collect() }
}

/// System
#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
#[schemars(extend("x-title" = "shortName", "x-summary" = ["{state|No state}"]))]
pub struct SystemEntry {
    /// System
    #[schemars(extend("readOnly" = true))]
    pub short_name: String,
    /// Its number in the recorder
    #[schemars(extend("readOnly" = true))]
    pub id: u32,
    /// State
    ///
    /// Two letters, like VA
    pub state: String,
    /// Who uses it
    ///
    /// For talkgroups whose name, tag and category don't say
    pub domain: Domain,
    #[serde(flatten)]
    pub talkgroups: Talkgroups,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Domain {
    /// Other, or a mix
    #[default]
    Other,
    /// Fire
    Fire,
    /// EMS
    Ems,
    /// Police
    Police,
    /// Transit
    Transit,
    /// Aviation
    Aviation,
}

impl Domain {
    fn name(self) -> &'static str {
        match self {
            Domain::Other => "other",
            Domain::Fire => "fire",
            Domain::Ems => "ems",
            Domain::Police => "police",
            Domain::Transit => "transit",
            Domain::Aviation => "aviation",
        }
    }
}

/// A system calls may be sent from.
#[derive(Clone, Debug)]
pub struct Sys {
    pub id: u32,
    pub short_name: String,
    /// Its short name as Radio2Text takes one: letters, digits, `.`, `_` and `-`.
    pub wire_name: String,
    pub name: String,
    pub kind: SystemKind,
    pub state: String,
    /// Why it isn't sent from: what's wrong with its state.
    pub unplaced: Option<String>,
    /// For talkgroups that don't say.
    pub domain: &'static str,
    pub filter: TalkgroupFilter,
}

/// The settings, checked.
pub struct Conf {
    pub config: Config,
    /// The server's address, with no slash at the end.
    pub server: String,
    /// `config.systems` as they should be: one for each system the recorder has told of.
    pub entries: Vec<SystemEntry>,
    systems: Vec<Sys>,
    /// What to call this recorder when it asks to be connected.
    pub recorder: String,
    /// The recorder's version.
    pub version: String,
}

impl Conf {
    pub fn of(setup: Setup<Config, NoConfig>) -> Result<Conf, String> {
        let config = setup.config;
        let server = config.server.trim().trim_end_matches('/').to_string();
        if !(server.starts_with("https://") || server.starts_with("http://")) {
            return Err(format!("Server: a web address (https://…), not \"{server}\""));
        }
        if server.starts_with("http://") && !is_near(&server) {
            return Err(format!(
                "Server: https://…, not \"{server}\": the key and the calls would be sent for anyone to read (http:// is only for a server on your own network)"
            ));
        }
        // Those already listed stay, in their order: a system that's off for now keeps its
        // location. (By id, which stays when a system is renamed; an entry written by hand may
        // have only the name.)
        let mut entries = config.systems.clone();
        let mut systems = Vec::new();
        for s in &setup.systems {
            let at = entries.iter().position(|e| e.id != 0 && e.id == s.id).or_else(|| entries.iter().position(|e| e.id == 0 && e.short_name == s.short_name));
            let at = at.unwrap_or_else(|| {
                entries.push(SystemEntry::default());
                entries.len() - 1
            });
            let e = &mut entries[at];
            (e.id, e.short_name) = (s.id, s.short_name.clone());
            let placed = place(&e.state);
            systems.push(Sys {
                id: s.id,
                short_name: s.short_name.clone(),
                wire_name: wire_name(&s.short_name, s.id),
                name: s.name.clone(),
                kind: s.kind,
                state: placed.clone().unwrap_or_default(),
                unplaced: placed.err(),
                domain: e.domain.name(),
                filter: e.talkgroups.filter_for(&s.short_name)?,
            });
        }
        let names: Vec<&str> = systems.iter().map(|s| s.short_name.as_str()).collect();
        // What Radio2Text calls this instance to begin with: the recorder's own name (a recorder
        // from 0.8.5 says it), else this copy of the plugin's, else its systems'.
        let recorder = called(&setup.host.recorder, &setup.copy.name, &names);
        Ok(Conf { server, entries, systems, recorder, version: setup.host.version, config })
    }

    /// A call's system: by its id, else (a call from before ids) its short name.
    pub fn system_of(&self, c: &CallRecord) -> Option<&Sys> {
        self.systems.iter().find(|s| if c.system_id != 0 { s.id == c.system_id } else { s.short_name == c.short_name })
    }

    /// Whether a call is one its owner lets go to the dataset, by the settings now: its system, or why not.
    pub fn allows(&self, c: &CallRecord) -> Result<&Sys, &'static str> {
        let sys = self.system_of(c).ok_or("not a system it's on for")?;
        // Encrypted in any part, whether or not the recorder had the key.
        if c.encrypted || c.decrypted || c.src_list.iter().any(|s| s.encrypted) {
            return Err("encrypted");
        }
        if sys.unplaced.is_some() {
            return Err("its system has no state");
        }
        if !sys.filter.passes(c.talkgroup) {
            return Err("talkgroup filter");
        }
        Ok(sys)
    }

    /// What to say of the systems that aren't sent from for want of a state.
    pub fn unplaced(&self) -> Option<String> {
        let mut by: HashMap<&str, Vec<&str>> = HashMap::new();
        for s in &self.systems {
            if let Some(why) = &s.unplaced {
                by.entry(why).or_default().push(&s.short_name);
            }
        }
        let mut said: Vec<String> = by.into_iter().map(|(why, who)| format!("{}: {why}", who.join(", "))).collect();
        said.sort();
        (!said.is_empty()).then(|| {
            format!(
                "Not sending from every system. {}. To fix it: in this plugin's settings, find Systems, press Edit beside the system and fill in State.",
                said.join(". ")
            )
        })
    }

    /// A line for the log: what's sent from.
    pub fn describe(&self) -> String {
        let on = self.systems.iter().filter(|s| s.unplaced.is_none());
        let said: Vec<String> = on
            .map(|s| {
                let place = &s.state;
                if s.filter.is_empty() {
                    format!("{} ({place})", s.short_name)
                } else {
                    format!("{} ({place}; talkgroups: {})", s.short_name, s.filter.describe())
                }
            })
            .collect();
        if said.is_empty() { "no system to sample yet".into() } else { format!("sampling {}", said.join(", ")) }
    }
}

/// A system's short name as Radio2Text takes one: up to 40 letters, digits, `.`, `_` and `-`. One that has to
/// be changed for that gets its system's number too, or two systems could come to the same name.
fn wire_name(short_name: &str, id: u32) -> String {
    let name: String = short_name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    if name == short_name && name.len() <= 40 {
        return name;
    }
    let end = format!("-{id}");
    name[..name.len().min(40 - end.len())].to_string() + &end
}

/// Whether `server` is this computer or one on its own network, by its address.
fn is_near(server: &str) -> bool {
    let Ok(uri) = server.parse::<ureq::http::Uri>() else { return false };
    let host = uri.host().unwrap_or("").trim_matches(['[', ']']).to_ascii_lowercase();
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => a.is_loopback() || a.is_private() || a.is_link_local(),
        Ok(IpAddr::V6(a)) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
        Err(_) => host == "localhost" || host.ends_with(".local"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_recorder_is_called() {
        assert_eq!(called(" Shack ", "second copy", &["wmata", "dcfd"]), "Shack");
        assert_eq!(called("", "second copy", &["wmata", "dcfd"]), "second copy");
        assert_eq!(called("", "", &["wmata", "dcfd"]), "wmata, dcfd", "an older recorder says no name");
        assert_eq!(called("", "", &[]), "Trunk Recorder Pro");
        assert_eq!(called(&"x".repeat(80), "", &[]).len(), 60);
    }

    #[test]
    fn a_systems_name_is_its_own() {
        assert_eq!(wire_name("county-1.a_b", 3), "county-1.a_b");
        assert_eq!((wire_name("Fire A", 3), wire_name("Fire?A", 4), wire_name("Fire_A", 5)), ("Fire_A-3".into(), "Fire_A-4".into(), "Fire_A".into()));
        assert_eq!((wire_name("消防", 1), wire_name("警察", 2)), ("__-1".into(), "__-2".into()));
        let long = "x".repeat(41);
        assert_eq!((wire_name(&long, 12).len(), wire_name(&long[1..], 12)), (40, long[1..].to_string()));
        assert!(wire_name(&long, 12).ends_with("x-12"));
    }

    #[test]
    fn plain_http_is_only_for_a_server_nearby() {
        for near in ["http://127.0.0.1:8791", "http://localhost:8791", "http://192.168.1.5", "http://10.0.0.2:80", "http://[::1]:8791", "http://attic.local"] {
            assert!(is_near(near), "{near}");
        }
        for far in ["http://radio2text.com", "http://8.8.8.8", "http://127.0.0.1@radio2text.com", "http://localhost.radio2text.com", "http://"] {
            assert!(!is_near(far), "{far}");
        }
    }
}
