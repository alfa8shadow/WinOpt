use std::{fs::File, io, path::Path};

/// Hold for the complete OS operation, including verification and compensation.
/// A single per-user lock covers GUI, CLI and portable copies with different databases.
pub fn acquire() -> io::Result<File> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("WinOpt");
    std::fs::create_dir_all(&root)?;
    lock_file(&root.join("writer.lock"))
}
fn lock_file(path: &Path) -> io::Result<File> {
    let f = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    f.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => io::Error::new(
            io::ErrorKind::WouldBlock,
            "WinOpt is already changing settings. Wait for the active operation to finish.",
        ),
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
