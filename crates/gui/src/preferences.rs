//! Only presentation and monitoring preferences. Never persist approval flags.
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Preferences {
    pub dark: bool,
    pub expert: bool,
    pub live: bool,
    pub live_gpu: bool,
    pub slow: bool,
    pub pause_unfocused: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            dark: true,
            expert: false,
            live: true,
            live_gpu: true,
            slow: false,
            pause_unfocused: true,
        }
    }
}
impl Preferences {
    pub fn cadence(self, hidden: bool, focused: bool, capturing: bool) -> u64 {
        if !self.live || hidden || capturing || (self.pause_unfocused && !focused) {
            0
        } else if self.slow {
            10
        } else {
            2
        }
    }
    pub(super) fn path() -> io::Result<PathBuf> {
        let root = std::env::var_os("APPDATA")
            .filter(|p| !p.is_empty())
            .ok_or_else(|| io::Error::other("APPDATA unavailable"))?;
        Ok(PathBuf::from(root).join("WinOpt").join("desktop.json"))
    }
    pub fn load() -> io::Result<Self> {
        let bytes = match fs::read(Self::path()?) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            result => result?,
        };
        Self::decode(&bytes)
    }
    fn decode(bytes: &[u8]) -> io::Result<Self> {
        let v: Value = serde_json::from_slice(bytes)?;
        if !v.is_object() {
            return Err(io::Error::other("invalid desktop preferences"));
        }
        let default = Self::default();
        Ok(Self {
            dark: v["dark"].as_bool().unwrap_or(default.dark),
            expert: v["expert"].as_bool().unwrap_or(default.expert),
            live: v["live"].as_bool().unwrap_or(default.live),
            live_gpu: v["live_gpu"].as_bool().unwrap_or(default.live_gpu),
            slow: v["slow"].as_bool().unwrap_or(default.slow),
            pause_unfocused: v["pause_unfocused"]
                .as_bool()
                .unwrap_or(default.pause_unfocused),
        })
    }
    fn encode(self) -> Value {
        json!({"dark":self.dark,"expert":self.expert,"live":self.live,"live_gpu":self.live_gpu,
            "slow":self.slow,"pause_unfocused":self.pause_unfocused})
    }
    pub fn save(self) -> io::Result<()> {
        write_file(&Self::path()?, &serde_json::to_vec_pretty(&self.encode())?)
    }
}

pub(super) fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_display_and_monitoring_choices_round_trip() {
        let prefs =
            Preferences::decode(br#"{"live":false,"dark":false,"expert":true,"approved":true}"#)
                .unwrap();
        assert!(!prefs.live && !prefs.dark && prefs.expert);
        assert!(prefs.live_gpu);
        let expert = Preferences {
            expert: true,
            ..prefs
        };
        assert_eq!(
            Preferences::decode(expert.encode().to_string().as_bytes()).unwrap(),
            expert
        );
        let off = Preferences::decode(br#"{"live_gpu":false}"#).unwrap();
        assert!(off.live && !off.live_gpu);
        assert_eq!(off.encode()["live_gpu"], false);
        assert!(prefs.encode().get("approved").is_none());
        assert_eq!(
            Preferences::decode(prefs.encode().to_string().as_bytes()).unwrap(),
            prefs
        );
        assert!(Preferences::decode(b"[]").is_err());
    }
    #[test]
    fn sampling_stops_for_captures_or_explicit_pauses() {
        let mut p = Preferences::default();
        assert_eq!(p.cadence(false, false, false), 0);
        assert_eq!(p.cadence(false, true, false), 2);
        p.slow = true;
        p.pause_unfocused = true;
        assert_eq!(p.cadence(false, true, false), 10);
        for (hidden, focused, capture) in [
            (true, true, false),
            (false, false, false),
            (false, true, true),
        ] {
            assert_eq!(p.cadence(hidden, focused, capture), 0);
        }
        p.live = false;
        assert_eq!(p.cadence(false, true, false), 0);
    }
}
