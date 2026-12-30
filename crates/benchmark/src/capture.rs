//! PresentMon console compatibility and ownership of a single capture process.
use super::{BenchmarkError, is_elevated};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn unavailable(message: impl Into<String>) -> BenchmarkError {
    BenchmarkError::CaptureUnavailable(message.into())
}

#[derive(Clone, Debug, Serialize)]
pub struct PresentMonCapabilities {
    pub version: Option<String>,
    pub help_exit_code: Option<i32>,
    pub options: BTreeMap<String, String>,
}

const OPTIONS: &[&str] = &[
    "process_id",
    "process_name",
    "output_file",
    "timed",
    "terminate_after_timed",
    "terminate_on_proc_exit",
    "session_name",
    "no_console_stats",
    "v1_metrics",
    "v2_metrics",
];

impl PresentMonCapabilities {
    fn parse(help: &str, code: Option<i32>) -> Self {
        let mut options = BTreeMap::new();
        let mut version = None;
        for line in help.lines() {
            let mut words = line.trim_start_matches('\u{feff}').split_whitespace();
            let Some(first) = words.next() else { continue };
            if first.eq_ignore_ascii_case("PresentMon") && version.is_none() {
                version = words
                    .find(|word| {
                        let token = word.trim_start_matches(['v', 'V']);
                        token.starts_with(|c: char| c.is_ascii_digit()) && token.contains('.')
                    })
                    .map(str::to_owned);
            }
            // Only take a switch from the option column, never from help prose.
            let flag = first.trim_end_matches([',', ':', '=']);
            let Some(name) = flag.strip_prefix("--").or_else(|| flag.strip_prefix('-')) else {
                continue;
            };
            let name = name.to_ascii_lowercase();
            if OPTIONS.contains(&name.as_str()) {
                options.insert(name, flag.to_owned());
            }
        }
        Self {
            version,
            help_exit_code: code,
            options,
        }
    }

    fn option(&self, name: &str) -> Result<&str, BenchmarkError> {
        self.options.get(name).map(String::as_str).ok_or_else(|| unavailable(format!(
            "PresentMon {} does not advertise --{name}. Use the Intel PresentMon console executable (e.g. 2.6.1) with independent session support.",
            self.version.as_deref().unwrap_or("(unknown version)")
        )))
    }

    pub fn check_timed_pid(&self) -> Result<(), BenchmarkError> {
        for name in [
            "session_name",
            "output_file",
            "process_id",
            "timed",
            "terminate_after_timed",
        ] {
            self.option(name)?;
        }
        Ok(())
    }

    fn arguments(
        &self,
        args: &[String],
        output: &Path,
        session: &str,
    ) -> Result<Vec<String>, BenchmarkError> {
        let mut result = vec![self.option("session_name")?.to_owned(), session.to_owned()];
        if let Some(flag) = self.options.get("no_console_stats") {
            result.push(flag.clone());
        }
        let mut input = args.iter();
        let mut seen = std::collections::BTreeSet::new();
        while let Some(flag) = input.next() {
            if !seen.insert(flag.as_str()) {
                return Err(unavailable(format!("Repeated capture option {flag}")));
            }
            let name = flag
                .strip_prefix("--")
                .ok_or_else(|| unavailable(format!("Unsupported capture option {flag}")))?;
            match name {
                "terminate_after_timed" | "terminate_on_proc_exit" => {
                    result.push(self.option(name)?.to_owned());
                }
                "output_file" | "process_name" | "process_id" | "timed" => {
                    let value = input
                        .next()
                        .filter(|v| !v.trim().is_empty() && !v.starts_with('-'))
                        .ok_or_else(|| unavailable(format!("Missing value for {flag}")))?;
                    if name == "output_file" && Path::new(value) != output {
                        return Err(unavailable("Capture output path mismatch"));
                    }
                    if matches!(name, "process_id" | "timed")
                        && !value.parse::<u32>().is_ok_and(|n| n > 0)
                    {
                        return Err(unavailable(format!("Invalid value for {flag}")));
                    }
                    result.extend([self.option(name)?.to_owned(), value.clone()]);
                }
                _ => return Err(unavailable(format!("Unsupported capture option {flag}"))),
            }
        }
        if seen.contains("--process_name") && seen.contains("--process_id") {
            return Err(unavailable("Specify either a process name or a PID"));
        }
        if !seen.contains("--output_file") {
            return Err(unavailable("Missing --output_file"));
        }
        Ok(result)
    }
}

fn session_name() -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "WinOpt-{}-{stamp}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

// Drain both pipes concurrently. A verbose recorder must never block on a full pipe.
type Diagnostics = mpsc::Receiver<io::Result<String>>;

fn drain(mut pipe: impl Read + Send + 'static) -> Diagnostics {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut read = || -> io::Result<String> {
            let mut bytes = Vec::new();
            (&mut pipe).take(64 * 1024).read_to_end(&mut bytes)?;
            io::copy(&mut pipe, &mut io::sink())?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        };
        let _ = send.send(read());
    });
    receive
}

#[derive(Debug)]
struct Recorder {
    child: Child,
    stdout: Diagnostics,
    stderr: Diagnostics,
}

impl Recorder {
    fn spawn(exe: &Path, args: &[String]) -> Result<Self, BenchmarkError> {
        let mut command = Command::new(exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        Self::launch(command.args(args))
    }

    fn launch(command: &mut Command) -> Result<Self, BenchmarkError> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| unavailable(format!("Cannot start {:?}: {e}", command.get_program())))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| unavailable("Missing PresentMon stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| unavailable("Missing PresentMon stderr"))?;
        Ok(Self {
            child,
            stdout: drain(stdout),
            stderr: drain(stderr),
        })
    }

    fn messages(&self) -> Result<String, BenchmarkError> {
        // A launcher may exit but leave a pipe open in another process.
        let read = |rx: &Diagnostics| {
            rx.recv_timeout(Duration::from_secs(1))
                .map_err(|e| unavailable(format!("PresentMon diagnostics unavailable: {e}")))?
                .map_err(|e| unavailable(format!("Cannot read PresentMon diagnostics: {e}")))
        };
        Ok(format!("{}\n{}", read(&self.stderr)?, read(&self.stdout)?)
            .trim()
            .to_owned())
    }

    fn stop(&mut self) -> io::Result<()> {
        if self.child.try_wait()?.is_none() {
            self.child.kill()?;
            self.child.wait()?;
        }
        Ok(())
    }
}

fn excerpt(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(2048)
        .collect()
}

/// Intel prints its version and help on stderr and may return a nonzero code.
/// Check advertised flags rather than guessing from the vendor or filename.
pub fn probe_presentmon(exe: &Path) -> Result<PresentMonCapabilities, BenchmarkError> {
    let exe = exe
        .canonicalize()
        .map_err(|e| unavailable(format!("{}: {e}", exe.display())))?;
    // Reuse a successful probe across paired captures, but recheck a replaced binary.
    type Cached = (PathBuf, SystemTime, u64, PresentMonCapabilities);
    static CACHE: std::sync::Mutex<Option<Cached>> = std::sync::Mutex::new(None);
    let metadata = exe.metadata()?;
    let modified = metadata.modified().ok();
    if let Ok(cache) = CACHE.lock()
        && let Some((path, time, size, caps)) = cache.as_ref()
        && *path == exe
        && Some(*time) == modified
        && *size == metadata.len()
    {
        return Ok(caps.clone());
    }
    let mut probe = Recorder::spawn(&exe, &["--help".into()])?;
    let start = Instant::now();
    loop {
        if let Some(exit) = probe.child.try_wait()? {
            let help = probe.messages()?;
            let caps = PresentMonCapabilities::parse(&help, exit.code());
            if caps.options.is_empty() {
                return Err(unavailable(format!(
                    "{} did not report PresentMon console options (--help, {exit}). Use the Intel PresentMon console executable. {}",
                    exe.display(),
                    excerpt(&help)
                )));
            }
            if let Some(time) = modified
                && let Ok(mut cache) = CACHE.lock()
            {
                *cache = Some((exe, time, metadata.len(), caps.clone()));
            }
            return Ok(caps);
        }
        if start.elapsed() >= Duration::from_secs(5) {
            probe.stop()?;
            return Err(unavailable(format!("{} --help timed out", exe.display())));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[derive(Debug)]
pub struct PresentMonCapture {
    executable: PathBuf,
    output: PathBuf,
    session: String,
    version: Option<String>,
    recorder: Option<Recorder>,
    started: Instant,
    timeout: Option<Duration>,
}

impl PresentMonCapture {
    /// All fixed-duration game captures use the same validated arguments.
    pub fn timed_pid(
        executable: &Path,
        output: &Path,
        pid: u32,
        seconds: u32,
    ) -> Result<Self, BenchmarkError> {
        Self::start(
            executable,
            output,
            &[
                "--output_file".into(),
                output.display().to_string(),
                "--process_id".into(),
                pid.to_string(),
                "--timed".into(),
                seconds.to_string(),
                "--terminate_after_timed".into(),
            ],
        )
    }

    pub fn start(
        executable: impl Into<PathBuf>,
        output: impl Into<PathBuf>,
        arguments: &[String],
    ) -> Result<Self, BenchmarkError> {
        let executable = executable.into();
        let output = output.into();
        if !executable.is_file() {
            return Err(unavailable(format!(
                "PresentMon executable was not found: {}",
                executable.display()
            )));
        }
        if !is_elevated() {
            return Err(unavailable(
                "PresentMon requires elevated ETW capture permissions. Run from an administrator terminal.",
            ));
        }
        let executable = executable.canonicalize()?;
        let caps = probe_presentmon(&executable)?;
        Self::start_probed(executable, output, arguments, caps)
    }

    fn start_probed(
        executable: PathBuf,
        output: PathBuf,
        arguments: &[String],
        caps: PresentMonCapabilities,
    ) -> Result<Self, BenchmarkError> {
        let session = session_name();
        let args = caps.arguments(arguments, &output, &session)?;
        let timeout = arguments
            .windows(2)
            .find(|a| a[0] == "--timed")
            .and_then(|a| a[1].parse::<u32>().ok())
            .map(deadline);
        // Reserve the path atomically. Never read or truncate a previous recording.
        File::create_new(&output).map_err(|e| {
            unavailable(format!(
                "Cannot reserve {}. Choose a new writable CSV path. {e}",
                output.display()
            ))
        })?;
        let recorder = Recorder::spawn(&executable, &args)?;
        Ok(Self {
            executable,
            output,
            session,
            version: caps.version,
            recorder: Some(recorder),
            started: Instant::now(),
            timeout,
        })
    }

    pub fn recorder_pid(&self) -> Option<u32> {
        self.recorder.as_ref().map(|r| r.child.id())
    }

    pub fn executable(&self) -> &Path {
        &self.executable
    }
    pub fn output(&self) -> &Path {
        &self.output
    }
    pub fn session_name(&self) -> &str {
        &self.session
    }
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub fn wait_timed(&mut self, seconds: u32) -> Result<ExitStatus, BenchmarkError> {
        self.wait_cancellable(seconds, || false)
    }

    pub fn wait_cancellable(
        &mut self,
        seconds: u32,
        cancel: impl FnMut() -> bool,
    ) -> Result<ExitStatus, BenchmarkError> {
        self.timeout = Some(deadline(seconds));
        self.wait_until(cancel)
    }

    pub fn wait(&mut self) -> Result<ExitStatus, BenchmarkError> {
        self.wait_until(|| false)
    }

    pub fn wait_until(
        &mut self,
        mut cancel: impl FnMut() -> bool,
    ) -> Result<ExitStatus, BenchmarkError> {
        loop {
            if cancel() {
                self.stop()?;
                return Err(unavailable(format!("Capture {} cancelled", self.session)));
            }
            if let Some(status) = self.try_finish()? {
                return Ok(status);
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    pub fn try_finish(&mut self) -> Result<Option<ExitStatus>, BenchmarkError> {
        let recorder = self
            .recorder
            .as_mut()
            .ok_or(BenchmarkError::CaptureNotRunning)?;
        let Some(status) = recorder.child.try_wait()? else {
            if self
                .timeout
                .is_some_and(|limit| self.started.elapsed() >= limit)
            {
                self.stop()?;
                return Err(unavailable(format!(
                    "{} (PresentMon {}, session {}) timed out writing {}",
                    self.executable.display(),
                    self.version().unwrap_or("unknown"),
                    self.session,
                    self.output.display()
                )));
            }
            return Ok(None);
        };
        let messages = self
            .recorder
            .take()
            .ok_or(BenchmarkError::CaptureNotRunning)?
            .messages()?;
        let failure = |reason: &str| {
            unavailable(format!(
                "{} (PresentMon {}, session {}, {status}, CSV {}): {reason}. {}",
                self.executable.display(),
                self.version().unwrap_or("unknown"),
                self.session,
                self.output.display(),
                excerpt(&messages)
            ))
        };
        if !status.success() {
            return Err(failure(
                "Recorder failed. Check ETW permissions and recorder compatibility",
            ));
        }
        let file = File::open(&self.output).map_err(|e| failure(&e.to_string()))?;
        let empty = || {
            failure(
                "No frame rows. Check the game PID and active scene. Try Intel PresentMon 2.6.1 if the bundled FrameView recorder is incompatible",
            )
        };
        if file.metadata()?.len() == 0 {
            return Err(empty());
        }
        // Check the schema and the first frame here. Consumers parse the full file once.
        if super::parse_csv(file, super::CsvPurpose::First)
            .map_err(|e| failure(&e.to_string()))?
            .is_empty()
        {
            return Err(empty());
        }
        Ok(Some(status))
    }

    pub fn stop(&mut self) -> Result<(), BenchmarkError> {
        if let Some(recorder) = &mut self.recorder {
            recorder
                .stop()
                .map_err(|e| unavailable(format!("Cannot stop session {}: {e}", self.session)))?;
        }
        self.recorder = None;
        Ok(())
    }

    pub fn is_running(&mut self) -> bool {
        self.recorder
            .as_mut()
            .is_some_and(|r| matches!(r.child.try_wait(), Ok(None)))
    }
}

fn deadline(seconds: u32) -> Duration {
    Duration::from_secs(u64::from(seconds) + 15)
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests;
