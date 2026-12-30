use super::*;
use std::fs;

const HELP: &str = "\u{feff}PresentMon 2.6.1\r\n\
    Capture Target Options:\n  --process_id id   Record one PID\n  --process_name name\n\
    Output Options:\n  --output_file path\n  --no_console_stats\n\
    Recording Options:\n  --timed seconds\n\
    Execution Options:\n  --session_name name\n  --terminate_after_timed\n  --stop_existing_session\n  --terminate_existing_session\n  --restart_as_admin\n";

fn args(path: &Path) -> Vec<String> {
    [
        "--output_file",
        path.to_str().unwrap(),
        "--process_id",
        "23",
        "--timed",
        "30",
        "--terminate_after_timed",
    ]
    .map(str::to_owned)
    .into()
}

#[test]
fn adapts_to_advertised_console_dialect_without_session_takeover() {
    let path = Path::new("new capture.csv");
    let caps = PresentMonCapabilities::parse(HELP, Some(1));
    assert_eq!(caps.version.as_deref(), Some("2.6.1"));
    assert_eq!(caps.help_exit_code, Some(1));
    caps.check_timed_pid().unwrap();
    let command = caps.arguments(&args(path), path, "private").unwrap();
    assert_eq!(
        &command[..3],
        ["--session_name", "private", "--no_console_stats"]
    );
    assert_eq!(command[3..], args(path));
    let old = HELP.replace("--no_console_stats", "").replace("--", "-");
    let caps = PresentMonCapabilities::parse(&old, None);
    caps.check_timed_pid().unwrap();
    assert_eq!(
        caps.arguments(&args(path), path, "another").unwrap(),
        [
            "-session_name",
            "another",
            "-output_file",
            "new capture.csv",
            "-process_id",
            "23",
            "-timed",
            "30",
            "-terminate_after_timed"
        ]
    );
}

#[test]
fn capability_check_and_arguments_fail_closed() {
    let path = Path::new("new.csv");
    for flag in [
        "session_name",
        "output_file",
        "process_id",
        "timed",
        "terminate_after_timed",
    ] {
        let help = HELP
            .replace(&format!("--{flag} "), "prose --absent ")
            .replace(&format!("--{flag}\n"), "other option\n");
        let caps =
            PresentMonCapabilities::parse(&format!("{help} See --{flag} for details."), Some(1));
        assert!(
            caps.check_timed_pid()
                .unwrap_err()
                .to_string()
                .contains(flag)
        );
        assert!(caps.arguments(&args(path), path, "mine").is_err());
    }
    let caps = PresentMonCapabilities::parse(HELP, None);
    for option in [
        "--stop_existing_session",
        "--terminate_existing_session",
        "--session_name",
        "--restart_as_admin",
        "-session_name",
        "--unknown",
    ] {
        let mut bad = args(path);
        bad.push(option.into());
        assert!(caps.arguments(&bad, path, "mine").is_err());
        let mut bad = args(path);
        bad.extend(["--process_name".into(), option.into()]);
        assert!(caps.arguments(&bad, path, "mine").is_err());
    }
    assert!(
        caps.arguments(&args(path), Path::new("different.csv"), "mine")
            .is_err()
    );
    assert!(caps.arguments(&[], path, "mine").is_err());
}

#[test]
fn concurrent_names_are_distinct_and_not_user_derived() {
    let threads: Vec<_> = (0..8)
        .map(|_| thread::spawn(|| (0..32).map(|_| session_name()).collect::<Vec<_>>()))
        .collect();
    let names: std::collections::BTreeSet<_> = threads
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    assert_eq!(names.len(), 256);
    assert!(
        names
            .iter()
            .all(|n| n.starts_with("WinOpt-") && n.is_ascii())
    );
}

fn blank_capture() -> PresentMonCapture {
    let session = session_name();
    PresentMonCapture {
        output: std::env::temp_dir().join(format!("{session}.csv")),
        executable: std::env::current_exe().unwrap(),
        session,
        version: Some("2.6.1".into()),
        recorder: None,
        started: Instant::now(),
        timeout: Some(Duration::from_secs(10)),
    }
}

#[test]
fn reservation_protects_existing_measurements() {
    let c = blank_capture();
    fs::write(c.output(), "previous recording").unwrap();
    let result = PresentMonCapture::start_probed(
        c.executable.clone(),
        c.output.clone(),
        &args(c.output()),
        PresentMonCapabilities::parse(HELP, Some(0)),
    );
    assert!(result.unwrap_err().to_string().contains("reserve"));
    assert_eq!(
        fs::read_to_string(c.output()).unwrap(),
        "previous recording"
    );
    fs::remove_file(c.output()).unwrap();
}

#[test]
fn zero_exit_requires_a_readable_frame_and_errors_have_context() {
    for data in [
        "",
        "TimeInMs,MsBetweenPresents\n",
        "bad,header\n1,2\n",
        "TimeInMs,MsBetweenPresents\n0,NA\n",
        "TimeInMs,MsBetweenPresents\n0,5\n",
    ] {
        let mut c = blank_capture();
        c.recorder = Some(Recorder::spawn(c.executable(), &["--help".into()]).unwrap());
        fs::write(c.output(), data).unwrap();
        let result = c.wait();
        if data.ends_with("0,5\n") {
            assert!(result.unwrap().success());
        } else {
            let error = result.unwrap_err().to_string();
            assert!(
                error.contains("2.6.1") && error.contains(c.session_name()),
                "{error}"
            );
            if data.lines().count() < 2 {
                assert!(error.contains("No frame rows"));
            }
        }
        assert!(matches!(
            c.try_finish(),
            Err(BenchmarkError::CaptureNotRunning)
        ));
        fs::remove_file(c.output()).unwrap();
    }
}

#[test]
fn includes_stderr_and_limits_retained_output() {
    let mut c = blank_capture();
    c.recorder = Some(Recorder::spawn(c.executable(), &["--invalid-winopt-test".into()]).unwrap());
    let error = c.wait().unwrap_err().to_string();
    assert!(
        error.contains("invalid-winopt-test") && error.contains(c.session_name()),
        "{error}"
    );
    let received = drain(io::Cursor::new(vec![b'x'; 200_000]));
    assert_eq!(received.recv().unwrap().unwrap().len(), 64 * 1024);
}

#[test]
fn cancel_or_timeout_only_ends_the_owned_child() {
    const CHILD: &str = "WINOPT_TEST_SLEEP";
    if std::env::var_os(CHILD).is_some() {
        thread::sleep(Duration::from_secs(5));
        return;
    }
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "capture::tests::cancel_or_timeout_only_ends_the_owned_child",
    ])
    .env(CHILD, "1");
    let mut sibling = Recorder::launch(&mut cmd).unwrap();
    for cancelled in [true, false] {
        let mut c = blank_capture();
        c.recorder = Some(Recorder::launch(&mut cmd).unwrap());
        c.timeout = Some(Duration::ZERO);
        let error = c.wait_until(|| cancelled).unwrap_err().to_string();
        assert!(
            error.contains(if cancelled { "cancelled" } else { "timed out" }),
            "{error}"
        );
        assert!(c.recorder_pid().is_none());
        assert!(sibling.child.try_wait().unwrap().is_none());
    }
    sibling.stop().unwrap();
}
