//! What the plugin keeps for itself between runs, in its data folder: the instance key it was given
//! when it was connected (the user never sees it), and a connection waiting to be approved.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    /// The key, and the server that gave it: it's sent to no other.
    pub key: String,
    pub server: String,
    /// A pasted key that connecting has since replaced, by the part that isn't secret: if it
    /// can't be cleared from the settings, it isn't used all the same.
    pub replaced: String,
    pub pairing: Option<Pairing>,
}

impl State {
    /// Whether the pasted key `key` is one that connecting has replaced.
    pub fn has_replaced(&self, key: &str) -> bool {
        !self.replaced.is_empty() && which(key.trim()) == self.replaced
    }
}

/// Asked to be connected; its owner hasn't said yes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    pub server: String,
    pub code: String,
    pub secret: String,
    pub url: String,
    pub poll_s: u64,
    /// When its code has run out, Unix s by this computer's clock (0: one kept by an older version).
    #[serde(default)]
    pub until: u64,
}

pub struct Store {
    file: PathBuf,
    pub state: State,
}

impl Store {
    pub fn open(file: PathBuf) -> Store {
        let state = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Store { file, state }
    }

    pub fn save(&self) -> std::io::Result<()> {
        write_private(&self.file, &serde_json::to_vec(&self.state)?)
    }
}

/// Write `file` whole beside the old one, then put it in its place; only the recorder's user can read it.
pub fn write_private(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let new = file.with_extension("new");
    let _ = std::fs::remove_file(&new);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&new)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&new, file)
}

/// Whether `key` is written as an instance key is: `r2t_<8>_<32>`, lower-case letters and digits.
pub fn is_key(key: &str) -> bool {
    let part = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_lowercase());
    key.strip_prefix("r2t_").and_then(|k| k.split_once('_')).is_some_and(|(a, b)| part(a, 8) && part(b, 32))
}

/// The part of a key that says which it is and isn't secret.
pub fn which(key: &str) -> &str {
    key.get(..12).unwrap_or("")
}
