use std::{fs::File, io, path::Path};

/// Hold until the operation, readback and any compensation have finished.
/// Keep the per-user lock for interoperability with older WinOpt versions.
#[must_use = "dropping the guard releases the settings writer reservation"]
pub struct WriterGuard {
    _user: File,
    #[cfg(windows)]
    _machine: winsafe::guard::CloseHandleGuard<winsafe::HEVENT>,
}

fn busy() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "WinOpt is already changing settings. Wait for the active operation to finish.",
    )
}

pub fn acquire() -> io::Result<WriterGuard> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("WinOpt");
    acquire_at(&root, r"Global\WinOpt.SettingsWriter.v1")
}

fn acquire_at(root: &Path, _name: &str) -> io::Result<WriterGuard> {
    #[cfg(windows)]
    let machine = {
        use winsafe::{HEVENT, co};
        // An auto-reset event starts signalled only on creation. A zero-time
        // wait consumes that signal atomically. Reopening an existing event
        // cannot reset it. Closing the last handle (even on a crash) removes
        // the object. Never signal it or fall back on a namespace/ACL error.
        let error =
            |e| io::Error::other(format!("Cannot reserve the Windows settings writer: {e}"));
        let event = HEVENT::CreateEvent(None, false, true, Some(_name)).map_err(error)?;
        if event.WaitForSingleObject(Some(0)).map_err(error)? != co::WAIT::OBJECT_0 {
            return Err(busy());
        }
        event
    };
    std::fs::create_dir_all(root)?;
    Ok(WriterGuard {
        _user: lock_file(&root.join("writer.lock"))?,
        #[cfg(windows)]
        _machine: machine,
    })
}

fn lock_file(path: &Path) -> io::Result<File> {
    let f = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    f.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => busy(),
        std::fs::TryLockError::Error(err) => err,
    })?;
    Ok(f)
}
#[test]
fn one_writer_until_handle_closes() {
    let path = std::env::temp_dir().join(format!("winopt-test-writer-{}.lock", std::process::id()));
    let first = lock_file(&path).unwrap();
    assert_eq!(
        lock_file(&path).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    drop(first);
    drop(lock_file(&path).unwrap());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn legacy_lock_blocks_new_writers_until_release() {
    let root = std::env::temp_dir().join(format!("winopt-legacy-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let name = format!(r"Global\WinOpt.TestLegacy.{}", std::process::id());
    let path = root.join("writer.lock");
    let legacy = lock_file(&path).unwrap();
    assert!(matches!(acquire_at(&root, &name), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
    drop(legacy);
    let guard = acquire_at(&root, &name).unwrap();
    assert_eq!(
        lock_file(&path).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    drop(guard);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[cfg(windows)]
#[test]
fn separate_profiles_contend_until_writer_process_exits() {
    use std::{
        env, fs,
        process::Command,
        thread,
        time::{Duration, Instant},
    };
    const CHILD: &str = "WINOPT_TEST_WRITER_PARENT";
    if let Ok(id) = env::var(CHILD) {
        let name = format!(r"Global\WinOpt.TestWriter.{id}");
        let root = env::temp_dir().join(format!("winopt-writer-{id}"));
        let _guard = acquire_at(&root.join("first"), &name).unwrap();
        fs::write(root.join("ready"), []).unwrap();
        thread::sleep(Duration::from_secs(30));
        return;
    }
    let id = std::process::id();
    let root = env::temp_dir().join(format!("winopt-writer-{id}"));
    fs::create_dir(&root).unwrap();
    let name = format!(r"Global\WinOpt.TestWriter.{id}");
    let mut child = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "writer::separate_profiles_contend_until_writer_process_exits",
        ])
        .env(CHILD, id.to_string())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while !root.join("ready").exists() && start.elapsed() < Duration::from_secs(10) {
        assert!(
            child.try_wait().unwrap().is_none(),
            "writer exited before holding the reservation"
        );
        thread::sleep(Duration::from_millis(20));
    }
    let second = root.join("second");
    let result = acquire_at(&second, &name);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(root.join("ready").exists());
    assert!(matches!(result,Err(e) if e.kind() == io::ErrorKind::WouldBlock));
    assert!(!second.exists());
    drop(acquire_at(&second, &name).unwrap());
    fs::remove_dir_all(root).unwrap();
}
