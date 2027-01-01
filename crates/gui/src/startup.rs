use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE},
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "WinOpt";
const BACKGROUND_ARGUMENT: &str = "--background";
const OWNERSHIP_ARGUMENT: &str = "--winopt-startup-id=winopt-v1";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StartupStatus {
    pub enabled: bool,
    pub stale_entry: bool,
    pub conflicting_entry: bool,
}

impl StartupStatus {
    pub fn warning(&self, russian: bool) -> Option<String> {
        if self.stale_entry {
            Some(if russian {
                "Запись автозапуска указывает на старый путь. Выключите автозапуск и включите его снова, чтобы обновить путь.".to_owned()
            } else {
                "The saved startup entry points to an old executable path. Turn startup off, then on again to update it.".to_owned()
            })
        } else if self.conflicting_entry {
            Some(if russian {
                "Имя WinOpt в автозапуске уже занято другой командой. Запись оставлена без изменений.".to_owned()
            } else {
                "The WinOpt startup value is owned by a different command. It was left unchanged."
                    .to_owned()
            })
        } else {
            None
        }
    }
}

pub fn status() -> Result<StartupStatus, String> {
    let executable = current_executable()?;
    let expected_command = startup_command(&executable);
    let executable_name = executable
        .file_name()
        .ok_or_else(|| "the current executable has no file name".to_owned())?;

    let root = RegKey::predef(HKEY_CURRENT_USER);
    let run_key = match root.open_subkey_with_flags(RUN_KEY, KEY_READ) {
        Ok(key) => key,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(StartupStatus::default());
        }
        Err(error) => return Err(format!("could not read the Windows startup key: {error}")),
    };

    let stored_command = match run_key.get_value::<String, _>(RUN_VALUE) {
        Ok(value) => value,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(StartupStatus::default());
        }
        Err(error) => return Err(format!("could not read the WinOpt startup value: {error}")),
    };

    if stored_command.eq_ignore_ascii_case(&expected_command) {
        Ok(StartupStatus {
            enabled: true,
            ..StartupStatus::default()
        })
    } else if command_belongs_to_executable(&stored_command, executable_name) {
        Ok(StartupStatus {
            enabled: true,
            stale_entry: true,
            conflicting_entry: false,
        })
    } else {
        Ok(StartupStatus {
            conflicting_entry: true,
            ..StartupStatus::default()
        })
    }
}

/// Adds or removes only WinOpt's own HKCU Run value. It never writes HKLM and
/// refuses to overwrite/delete a value that does not launch this executable
/// with both the --background argument and WinOpt's ownership marker.
pub fn set_enabled(enabled: bool) -> Result<StartupStatus, String> {
    let executable = current_executable()?;
    let expected_command = startup_command(&executable);
    let executable_name = executable
        .file_name()
        .ok_or_else(|| "the current executable has no file name".to_owned())?;
    let root = RegKey::predef(HKEY_CURRENT_USER);

    if enabled {
        let (run_key, _) = root.create_subkey(RUN_KEY).map_err(|error| {
            format!("could not open the Windows startup key for writing: {error}")
        })?;
        let existing = match run_key.get_value::<String, _>(RUN_VALUE) {
            Ok(value) => Some(value),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => {
                return Err(format!(
                    "could not inspect the existing WinOpt startup value: {error}"
                ));
            }
        };

        if existing
            .as_deref()
            .is_some_and(|value| !command_belongs_to_executable(value, executable_name))
        {
            return Err(
                "the WinOpt startup value is already used by another command; it was not overwritten"
                    .to_owned(),
            );
        }

        run_key
            .set_value(RUN_VALUE, &expected_command)
            .map_err(|error| format!("could not enable WinOpt startup: {error}"))?;
        let verified: String = run_key
            .get_value(RUN_VALUE)
            .map_err(|error| format!("could not verify the WinOpt startup value: {error}"))?;
        if !verified.eq_ignore_ascii_case(&expected_command) {
            return Err(
                "Windows startup registration did not match the requested command".to_owned(),
            );
        }
    } else {
        let run_key = match root.open_subkey_with_flags(RUN_KEY, KEY_READ | KEY_WRITE) {
            Ok(key) => key,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(StartupStatus::default());
            }
            Err(error) => {
                return Err(format!(
                    "could not open the Windows startup key for removal: {error}"
                ));
            }
        };
        let existing = match run_key.get_value::<String, _>(RUN_VALUE) {
            Ok(value) => Some(value),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => {
                return Err(format!(
                    "could not inspect the WinOpt startup value: {error}"
                ));
            }
        };

        if let Some(value) = existing {
            if !command_belongs_to_executable(&value, executable_name) {
                return Err(
                    "the existing WinOpt startup value does not belong to this executable; it was not deleted"
                        .to_owned(),
                );
            }
            run_key
                .delete_value(RUN_VALUE)
                .map_err(|error| format!("could not disable WinOpt startup: {error}"))?;
            match run_key.get_value::<String, _>(RUN_VALUE) {
                Ok(_) => {
                    return Err("the WinOpt startup value still exists after removal".to_owned());
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!(
                        "could not verify removal of the WinOpt startup value: {error}"
                    ));
                }
            }
        }
    }

    status()
}

fn current_executable() -> Result<PathBuf, String> {
    std::env::current_exe()
        .map_err(|error| format!("could not resolve the WinOpt executable path: {error}"))
}

fn startup_command(executable: &Path) -> String {
    format!(
        "\"{}\" {BACKGROUND_ARGUMENT} {OWNERSHIP_ARGUMENT}",
        executable.display()
    )
}

fn command_belongs_to_executable(command: &str, expected_file_name: &std::ffi::OsStr) -> bool {
    let command = command.trim();
    let (executable, arguments) = if let Some(quoted) = command.strip_prefix('"') {
        let Some(end_quote) = quoted.find('"') else {
            return false;
        };
        (&quoted[..end_quote], quoted[end_quote + 1..].trim())
    } else {
        let Some(separator) = command.find(char::is_whitespace) else {
            return false;
        };
        (&command[..separator], command[separator..].trim())
    };

    Path::new(executable).file_name().is_some_and(|file_name| {
        file_name.eq_ignore_ascii_case(expected_file_name)
            || (expected_file_name.eq_ignore_ascii_case("WinOpt.exe")
                && file_name.eq_ignore_ascii_case("winopt-gui.exe")
                && arguments == format!("{BACKGROUND_ARGUMENT} {OWNERSHIP_ARGUMENT}"))
    }) && {
        let arguments: Vec<_> = arguments.split_ascii_whitespace().collect();
        arguments
            .iter()
            .any(|argument| argument.eq_ignore_ascii_case(BACKGROUND_ARGUMENT))
            && arguments
                .iter()
                .any(|argument| argument.eq_ignore_ascii_case(OWNERSHIP_ARGUMENT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_command_quotes_executable_paths_with_spaces() {
        let executable = Path::new(r"C:\Program Files\WinOpt\WinOpt.exe");
        assert_eq!(
            startup_command(executable),
            r#""C:\Program Files\WinOpt\WinOpt.exe" --background --winopt-startup-id=winopt-v1"#
        );
    }

    #[test]
    fn ownership_check_accepts_only_the_same_executable_and_background_flag() {
        let executable_name = std::ffi::OsStr::new("WinOpt.exe");
        assert!(command_belongs_to_executable(
            r#""C:\Apps\WinOpt\WinOpt.exe" --background --winopt-startup-id=winopt-v1"#,
            executable_name
        ));
        assert!(command_belongs_to_executable(
            r#""C:\Apps\WinOpt\winopt-gui.exe" --background --winopt-startup-id=winopt-v1"#,
            executable_name
        ));
        assert!(!command_belongs_to_executable(
            r#""C:\Apps\WinOpt\winopt-gui.exe" --diag --background --winopt-startup-id=winopt-v1"#,
            executable_name
        ));
        assert!(!command_belongs_to_executable(
            r#""C:\Apps\WinOpt\other.exe" --background --winopt-startup-id=winopt-v1"#,
            executable_name
        ));
        assert!(!command_belongs_to_executable(
            r#""C:\Apps\WinOpt\WinOpt.exe" --help --winopt-startup-id=winopt-v1"#,
            executable_name
        ));
        assert!(!command_belongs_to_executable(
            r#""C:\Apps\WinOpt\WinOpt.exe""#,
            executable_name
        ));
        assert!(!command_belongs_to_executable(
            r#""C:\Apps\WinOpt\WinOpt.exe" --background"#,
            executable_name
        ));
    }
}
