//! Keep the official Intel console inside the portable executable. A capture
//! owns its own copy so simultaneous sessions never replace each other's files.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub const BUILTIN: &str = "@builtin";
pub const LICENSE: &str = include_str!("../assets/presentmon/LICENSE.txt");
#[cfg(any(windows, test))]
const IMAGE: &[u8] = include_bytes!("../assets/presentmon/PresentMon-2.6.1-x64.exe");

pub fn available(name: &str) -> bool {
    name == BUILTIN && cfg!(windows) || Path::new(name).is_file()
}

pub struct Recorder {
    pub path: PathBuf,
    lock: Option<fs::File>,
    owned: bool,
}

impl Recorder {
    pub fn open(name: &str) -> io::Result<Self> {
        if name != BUILTIN {
            return Ok(Self {
                path: name.into(),
                lock: None,
                owned: false,
            });
        }
        #[cfg(windows)]
        return Self::extract();
        #[cfg(not(windows))]
        Err(io::Error::other(
            "Intel PresentMon 2.6.1 requires Windows x64",
        ))
    }

    #[cfg(any(windows, test))]
    fn extract() -> io::Result<Self> {
        use std::io::{Read, Write};
        let suffix = getrandom::u64().map_err(|e| io::Error::other(e.to_string()))?;
        let dir = std::env::temp_dir().join(format!("WinOpt-{suffix:016x}"));
        fs::create_dir(&dir)?;
        let mut copy = Self {
            path: dir.join("PresentMon.exe"),
            lock: None,
            owned: false,
        };
        let mut file = match fs::File::create_new(&copy.path) {
            Ok(f) => f,
            Err(e) => {
                let _ = fs::remove_dir(dir);
                return Err(e);
            }
        };
        copy.owned = true;
        file.write_all(IMAGE)?;
        drop(file);
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Keep a read handle denying writes and deletion while the process uses this image.
            options.share_mode(1);
        }
        let mut locked = options.open(&copy.path)?;
        let mut bytes = Vec::with_capacity(IMAGE.len());
        (&mut locked)
            .take(IMAGE.len() as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes != IMAGE {
            return Err(io::Error::other("PresentMon verification failed"));
        }
        copy.lock = Some(locked);
        Ok(copy)
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        if self.owned {
            self.lock.take();
            let _ = fs::remove_file(&self.path);
            if let Some(dir) = self.path.parent() {
                let _ = fs::remove_dir(dir);
            }
        }
    }
}

fn flag(command: &str) -> Option<&'static str> {
    match command {
        "--presentmon-status" | "--capture-presentmon" => Some("--executable"),
        "--quick-check" | "--automatic-run" | "--experiment-run" => Some("--presentmon"),
        "--background-trial" | "--cpu-epp-trial" => Some("--measure-presentmon"),
        _ => None,
    }
}

pub fn diagnostics(mut args: Vec<String>) -> Result<(), String> {
    let mut recorder = None;
    if let Some(option) = args.first().and_then(|s| flag(s)) {
        if cfg!(windows) && option != "--measure-presentmon" && !args.iter().any(|a| a == option) {
            args.extend([option.to_owned(), BUILTIN.to_owned()]);
        }
        if let Some(i) = args
            .windows(2)
            .position(|pair| pair[0] == option && pair[1] == BUILTIN)
        {
            let copy = Recorder::open(BUILTIN).map_err(|e| e.to_string())?;
            args[i + 1] = copy
                .path
                .to_str()
                .ok_or("Non-Unicode temporary path")?
                .to_owned();
            recorder = Some(copy);
        }
    }
    let result = winopt_diag::run(args).map_err(|e| format!("{e:#}"));
    drop(recorder);
    result
}

impl super::WinOptApp {
    pub(super) fn recorder_choice(&mut self, ui: &mut eframe::egui::Ui) {
        let mut builtin = self.presentmon_executable == BUILTIN;
        if ui
            .checkbox(
                &mut builtin,
                self.tr(
                    "Встроенный Intel PresentMon 2.6.1",
                    "Bundled Intel PresentMon 2.6.1",
                ),
            )
            .changed()
        {
            self.presentmon_executable = if builtin {
                BUILTIN.into()
            } else {
                String::new()
            };
        }
        if !builtin {
            super::design::field(
                ui,
                self.tr("Путь к PresentMon.exe", "PresentMon executable"),
                &mut self.presentmon_executable,
            );
        }
        ui.collapsing(
            self.tr("Лицензия PresentMon", "PresentMon license"),
            |ui| {
                ui.small(LICENSE);
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_recorders_clean_up_only_their_own_files() {
        let a = Recorder::extract().unwrap();
        let b = Recorder::extract().unwrap();
        let first = a.path.clone();
        assert_ne!(first, b.path);
        drop(a);
        assert!(!first.parent().unwrap().exists());
        assert_eq!(fs::read(&b.path).unwrap(), IMAGE);
        let external = Recorder::open(b.path.to_str().unwrap()).unwrap();
        drop(external);
        assert!(b.path.exists());
    }
}
