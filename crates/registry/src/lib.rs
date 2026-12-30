use serde::{Deserialize, Serialize};
#[cfg(any(windows, test))]
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegistryData {
    String(String),
    ExpandString(String),
    U32(u32),
    U64(u64),
    Binary(Vec<u8>),
    MultiString(Vec<String>),
    Other { type_code: u32, bytes: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryValueInventory {
    pub key_path: String,
    pub value_name: String,
    pub data: Option<RegistryData>,
    pub status: ProbeStatus,
    pub observed_at_unix_ms: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProbeStatus {
    Available,
    NotFound,
    Unavailable,
    Unsupported,
    NotProbed,
}

pub trait RegistryProbe {
    fn query_value(
        &self,
        key_path: &str,
        value_name: &str,
    ) -> Result<RegistryValueInventory, RegistryProbeError>;
}

pub struct WindowsRegistry;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegistryKind {
    DWord,
    QWord,
    String,
    ExpandString,
    Binary,
    MultiString,
    Other(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryState {
    pub hive: String,
    pub key: String,
    pub value_name: String,
    pub existed: bool,
    pub kind: Option<RegistryKind>,
    pub value: Option<RegistryData>,
    pub observed_at_unix_ms: u64,
}

impl RegistryState {
    /// Observation time is audit metadata. Names are case-insensitive, data is not.
    pub fn same_setting_and_value(&self, other: &Self) -> bool {
        self.hive.eq_ignore_ascii_case(&other.hive)
            && self.key.eq_ignore_ascii_case(&other.key)
            && self.value_name.eq_ignore_ascii_case(&other.value_name)
            && self.existed == other.existed
            && self.kind == other.kind
            && self.value == other.value
    }
    pub fn contains_value(&self, data: &RegistryData) -> bool {
        self.existed
            && self.value.as_ref() == Some(data)
            && kind_for_data(data).is_ok_and(|kind| self.kind.as_ref() == Some(&kind))
    }
    pub fn setting_id(&self) -> String {
        format!("registry:{}:{}:{}", self.hive, self.key, self.value_name)
    }
}

impl WindowsRegistry {
    pub fn delete_state_value(
        &self,
        hive: &str,
        key: &str,
        value_name: &str,
    ) -> Result<(), RegistryProbeError> {
        #[cfg(windows)]
        {
            let root = hive_root(hive)?;
            let reg = match root.open_subkey_with_flags(key, winreg::enums::KEY_SET_VALUE) {
                Ok(reg) => reg,
                Err(error) if is_not_found(&error) => return Ok(()),
                Err(error) => return Err(RegistryProbeError::Unavailable(error.to_string())),
            };
            match reg.delete_value(value_name) {
                Ok(()) => Ok(()),
                Err(error) if is_not_found(&error) => Ok(()),
                Err(error) => Err(RegistryProbeError::Unavailable(error.to_string())),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (hive, key, value_name);
            Err(RegistryProbeError::Unsupported(
                "Windows Registry access is only available on Windows".to_owned(),
            ))
        }
    }

    pub fn inspect(
        &self,
        hive: &str,
        key: &str,
        value_name: &str,
    ) -> Result<RegistryState, RegistryProbeError> {
        #[cfg(windows)]
        {
            let root = hive_root(hive)?;
            let reg = match root.open_subkey(key) {
                Ok(reg) => reg,
                Err(error) => return read_error_state(error, hive, key, value_name),
            };
            let raw = match reg.get_raw_value(value_name) {
                Ok(value) => value,
                Err(error) => return read_error_state(error, hive, key, value_name),
            };
            let type_code = raw.vtype.clone() as u32;
            let bytes = raw.bytes.into_owned();
            let data = decode_registry_data(type_code, &bytes)?;
            Ok(RegistryState {
                hive: hive.to_ascii_uppercase(),
                key: key.to_owned(),
                value_name: value_name.to_owned(),
                existed: true,
                kind: Some(kind_for_type(type_code)?),
                value: Some(data),
                observed_at_unix_ms: unix_ms()?,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (hive, key, value_name);
            Err(RegistryProbeError::Unsupported(
                "Windows Registry access is only available on Windows".to_owned(),
            ))
        }
    }

    pub fn set(
        &self,
        hive: &str,
        key: &str,
        value_name: &str,
        proposed: &RegistryData,
    ) -> Result<(), RegistryProbeError> {
        #[cfg(windows)]
        {
            let root = hive_root(hive)?;
            let (reg, _) = root
                .create_subkey(key)
                .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?;
            let raw = encode_registry_data(proposed)?;
            reg.set_raw_value(value_name, &raw)
                .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))
        }
        #[cfg(not(windows))]
        {
            let _ = (hive, key, value_name, proposed);
            Err(RegistryProbeError::Unsupported(
                "Windows Registry access is only available on Windows".to_owned(),
            ))
        }
    }

    pub fn restore_if_unchanged(
        &self,
        state: &RegistryState,
        expected_current: &RegistryData,
    ) -> Result<(), RegistryProbeError> {
        let current = self.inspect(&state.hive, &state.key, &state.value_name)?;
        if !current.existed
            || current.kind.as_ref() != Some(&kind_for_data(expected_current)?)
            || current.value.as_ref() != Some(expected_current)
        {
            return Err(RegistryProbeError::Conflict(
                "registry value changed since the transaction was applied".to_owned(),
            ));
        }
        self.restore(state)
    }

    pub fn restore(&self, state: &RegistryState) -> Result<(), RegistryProbeError> {
        if !state.existed {
            if state.kind.is_some() || state.value.is_some() {
                return Err(RegistryProbeError::Unavailable(
                    "missing-value snapshot contains data".to_owned(),
                ));
            }
            return self.delete_state_value(&state.hive, &state.key, &state.value_name);
        }
        let (Some(kind), Some(value)) = (&state.kind, &state.value) else {
            return Err(RegistryProbeError::Unavailable(
                "registry snapshot is incomplete".to_owned(),
            ));
        };
        if Some(kind_for_data(value)?) != Some(kind.clone()) {
            return Err(RegistryProbeError::Unavailable(
                "registry snapshot kind does not match its value".to_owned(),
            ));
        }
        self.set(&state.hive, &state.key, &state.value_name, value)
    }

    fn inspect_path(
        &self,
        key_path: &str,
        value_name: &str,
    ) -> Result<RegistryState, RegistryProbeError> {
        let (hive, key) = split_registry_path(key_path)?;
        self.inspect(hive, key, value_name)
    }

    pub fn query_u32(
        &self,
        key_path: &str,
        value_name: &str,
    ) -> Result<Option<u32>, RegistryProbeError> {
        let state = self.inspect_path(key_path, value_name)?;
        if !state.existed {
            return Ok(None);
        }
        match state.value {
            Some(RegistryData::U32(value)) => Ok(Some(value)),
            Some(_) => Err(RegistryProbeError::Unsupported(
                "registry value exists but is not REG_DWORD".to_owned(),
            )),
            None => Err(RegistryProbeError::Unavailable(
                "existing registry value has no decoded data".to_owned(),
            )),
        }
    }

    pub fn set_u32(
        &self,
        key_path: &str,
        value_name: &str,
        value: u32,
    ) -> Result<(), RegistryProbeError> {
        let (hive, key) = split_registry_path(key_path)?;
        self.set(hive, key, value_name, &RegistryData::U32(value))
    }

    pub fn delete_value(&self, key_path: &str, value_name: &str) -> Result<(), RegistryProbeError> {
        let (hive, key) = split_registry_path(key_path)?;
        self.delete_state_value(hive, key, value_name)
    }
}

impl RegistryProbe for WindowsRegistry {
    fn query_value(
        &self,
        key_path: &str,
        value_name: &str,
    ) -> Result<RegistryValueInventory, RegistryProbeError> {
        let state = self.inspect_path(key_path, value_name)?;
        Ok(RegistryValueInventory {
            key_path: key_path.to_owned(),
            value_name: value_name.to_owned(),
            data: state.value,
            status: if state.existed {
                ProbeStatus::Available
            } else {
                ProbeStatus::NotFound
            },
            observed_at_unix_ms: Some(state.observed_at_unix_ms),
            reason: None,
        })
    }
}

fn split_registry_path(key_path: &str) -> Result<(&str, &str), RegistryProbeError> {
    let (hive, key) = key_path.split_once('\\').ok_or_else(|| {
        RegistryProbeError::Unsupported(
            "registry path must contain a supported hive and key".to_owned(),
        )
    })?;
    if key.is_empty() {
        return Err(RegistryProbeError::Unsupported(
            "registry key path is empty".to_owned(),
        ));
    }
    if !matches!(
        hive.to_ascii_uppercase().as_str(),
        "HKCR" | "HKCU" | "HKLM" | "HKU"
    ) {
        return Err(RegistryProbeError::Unsupported(format!(
            "unsupported registry hive: {hive}"
        )));
    }
    Ok((hive, key))
}

#[cfg(any(windows, test))]
fn missing_state(
    hive: &str,
    key: &str,
    value_name: &str,
) -> Result<RegistryState, RegistryProbeError> {
    Ok(RegistryState {
        hive: hive.to_ascii_uppercase(),
        key: key.to_owned(),
        value_name: value_name.to_owned(),
        existed: false,
        kind: None,
        value: None,
        observed_at_unix_ms: unix_ms()?,
    })
}

#[cfg(any(windows, test))]
fn unix_ms() -> Result<u64, RegistryProbeError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?
        .as_millis()
        .try_into()
        .map_err(|error: std::num::TryFromIntError| {
            RegistryProbeError::Unavailable(error.to_string())
        })
}

#[cfg(windows)]
fn hive_root(hive: &str) -> Result<winreg::RegKey, RegistryProbeError> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HKEY_USERS};
    let key = match hive.to_ascii_uppercase().as_str() {
        "HKCR" => RegKey::predef(HKEY_CLASSES_ROOT),
        "HKCU" => RegKey::predef(HKEY_CURRENT_USER),
        "HKLM" => RegKey::predef(HKEY_LOCAL_MACHINE),
        "HKU" => RegKey::predef(HKEY_USERS),
        _ => {
            return Err(RegistryProbeError::Unsupported(format!(
                "unsupported registry hive: {hive}"
            )));
        }
    };
    Ok(key)
}

#[cfg(any(windows, test))]
fn is_not_found(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

#[cfg(any(windows, test))]
fn read_error_state(
    error: std::io::Error,
    hive: &str,
    key: &str,
    value_name: &str,
) -> Result<RegistryState, RegistryProbeError> {
    if is_not_found(&error) {
        missing_state(hive, key, value_name)
    } else {
        Err(RegistryProbeError::Unavailable(error.to_string()))
    }
}

#[cfg(windows)]
fn kind_for_type(type_code: u32) -> Result<RegistryKind, RegistryProbeError> {
    use winreg::enums::*;
    match type_code {
        code if code == REG_DWORD as u32 => Ok(RegistryKind::DWord),
        code if code == REG_QWORD as u32 => Ok(RegistryKind::QWord),
        code if code == REG_SZ as u32 => Ok(RegistryKind::String),
        code if code == REG_EXPAND_SZ as u32 => Ok(RegistryKind::ExpandString),
        code if code == REG_BINARY as u32 => Ok(RegistryKind::Binary),
        code if code == REG_MULTI_SZ as u32 => Ok(RegistryKind::MultiString),
        code if supported_other_type(code) => Ok(RegistryKind::Other(code)),
        _ => Err(RegistryProbeError::Unsupported(format!(
            "unsupported registry type code: {type_code}"
        ))),
    }
}

#[cfg(windows)]
fn kind_for_data(value: &RegistryData) -> Result<RegistryKind, RegistryProbeError> {
    match value {
        RegistryData::U32(_) => Ok(RegistryKind::DWord),
        RegistryData::U64(_) => Ok(RegistryKind::QWord),
        RegistryData::String(_) => Ok(RegistryKind::String),
        RegistryData::ExpandString(_) => Ok(RegistryKind::ExpandString),
        RegistryData::Binary(_) => Ok(RegistryKind::Binary),
        RegistryData::MultiString(_) => Ok(RegistryKind::MultiString),
        RegistryData::Other { type_code, .. } if supported_other_type(*type_code) => {
            Ok(RegistryKind::Other(*type_code))
        }
        RegistryData::Other { type_code, .. } => Err(RegistryProbeError::Unsupported(format!(
            "unsupported registry type code: {type_code}"
        ))),
    }
}

#[cfg(not(windows))]
fn kind_for_data(value: &RegistryData) -> Result<RegistryKind, RegistryProbeError> {
    match value {
        RegistryData::U32(_) => Ok(RegistryKind::DWord),
        RegistryData::U64(_) => Ok(RegistryKind::QWord),
        RegistryData::String(_) => Ok(RegistryKind::String),
        RegistryData::ExpandString(_) => Ok(RegistryKind::ExpandString),
        RegistryData::Binary(_) => Ok(RegistryKind::Binary),
        RegistryData::MultiString(_) => Ok(RegistryKind::MultiString),
        RegistryData::Other { type_code, .. } => Ok(RegistryKind::Other(*type_code)),
    }
}

#[cfg(windows)]
fn supported_other_type(type_code: u32) -> bool {
    use winreg::enums::*;
    [
        REG_NONE,
        REG_DWORD_BIG_ENDIAN,
        REG_LINK,
        REG_RESOURCE_LIST,
        REG_FULL_RESOURCE_DESCRIPTOR,
        REG_RESOURCE_REQUIREMENTS_LIST,
    ]
    .iter()
    .any(|kind| kind.clone() as u32 == type_code)
}

#[cfg(windows)]
fn registry_type(type_code: u32) -> Result<winreg::enums::RegType, RegistryProbeError> {
    use winreg::enums::*;
    let kind = match type_code {
        code if code == REG_NONE as u32 => REG_NONE,
        code if code == REG_DWORD_BIG_ENDIAN as u32 => REG_DWORD_BIG_ENDIAN,
        code if code == REG_LINK as u32 => REG_LINK,
        code if code == REG_RESOURCE_LIST as u32 => REG_RESOURCE_LIST,
        code if code == REG_FULL_RESOURCE_DESCRIPTOR as u32 => REG_FULL_RESOURCE_DESCRIPTOR,
        code if code == REG_RESOURCE_REQUIREMENTS_LIST as u32 => REG_RESOURCE_REQUIREMENTS_LIST,
        _ => {
            return Err(RegistryProbeError::Unsupported(format!(
                "unsupported registry type code: {type_code}"
            )));
        }
    };
    Ok(kind)
}

#[cfg(windows)]
fn encode_registry_data(
    value: &RegistryData,
) -> Result<winreg::RegValue<'static>, RegistryProbeError> {
    use std::borrow::Cow;
    use winreg::RegValue;
    use winreg::enums::*;
    let (vtype, bytes) = match value {
        RegistryData::U32(value) => (REG_DWORD, value.to_le_bytes().to_vec()),
        RegistryData::U64(value) => (REG_QWORD, value.to_le_bytes().to_vec()),
        RegistryData::String(value) => (REG_SZ, encode_utf16_z(value)),
        RegistryData::ExpandString(value) => (REG_EXPAND_SZ, encode_utf16_z(value)),
        RegistryData::Binary(bytes) => (REG_BINARY, bytes.clone()),
        RegistryData::MultiString(values) => (REG_MULTI_SZ, encode_multi_string(values)),
        RegistryData::Other { type_code, bytes } => (registry_type(*type_code)?, bytes.clone()),
    };
    Ok(RegValue {
        bytes: Cow::Owned(bytes),
        vtype,
    })
}

#[cfg(windows)]
fn decode_registry_data(type_code: u32, bytes: &[u8]) -> Result<RegistryData, RegistryProbeError> {
    use winreg::enums::*;
    match type_code {
        code if code == REG_DWORD as u32 => {
            let raw: [u8; 4] = bytes.try_into().map_err(|_| {
                RegistryProbeError::Unavailable("REG_DWORD data must be four bytes".to_owned())
            })?;
            Ok(RegistryData::U32(u32::from_le_bytes(raw)))
        }
        code if code == REG_QWORD as u32 => {
            let raw: [u8; 8] = bytes.try_into().map_err(|_| {
                RegistryProbeError::Unavailable("REG_QWORD data must be eight bytes".to_owned())
            })?;
            Ok(RegistryData::U64(u64::from_le_bytes(raw)))
        }
        code if code == REG_SZ as u32 => Ok(RegistryData::String(decode_utf16_string(bytes)?)),
        code if code == REG_EXPAND_SZ as u32 => {
            Ok(RegistryData::ExpandString(decode_utf16_string(bytes)?))
        }
        code if code == REG_BINARY as u32 => Ok(RegistryData::Binary(bytes.to_vec())),
        code if code == REG_MULTI_SZ as u32 => {
            Ok(RegistryData::MultiString(decode_multi_string(bytes)?))
        }
        code if supported_other_type(code) => Ok(RegistryData::Other {
            type_code,
            bytes: bytes.to_vec(),
        }),
        _ => Err(RegistryProbeError::Unsupported(format!(
            "unsupported registry type code: {type_code}"
        ))),
    }
}

#[cfg(windows)]
fn encode_utf16_z(value: &str) -> Vec<u8> {
    value
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(windows)]
fn decode_utf16_units(bytes: &[u8]) -> Result<Vec<u16>, RegistryProbeError> {
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(RegistryProbeError::Unavailable(
            "registry UTF-16 data has an odd byte count".to_owned(),
        ));
    }
    Ok(pairs
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect())
}

#[cfg(windows)]
fn decode_utf16_string(bytes: &[u8]) -> Result<String, RegistryProbeError> {
    let mut units = decode_utf16_units(bytes)?;
    while units.last() == Some(&0) {
        units.pop();
    }
    String::from_utf16(&units).map_err(|error| RegistryProbeError::Unavailable(error.to_string()))
}

#[cfg(windows)]
fn encode_multi_string(values: &[String]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.encode_utf16().chain(std::iter::once(0)))
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(windows)]
fn decode_multi_string(bytes: &[u8]) -> Result<Vec<String>, RegistryProbeError> {
    let mut units = decode_utf16_units(bytes)?;
    while units.last() == Some(&0) {
        units.pop();
    }
    let mut values = Vec::new();
    let mut start = 0;
    for (index, unit) in units.iter().enumerate() {
        if *unit == 0 {
            values.push(
                String::from_utf16(&units[start..index])
                    .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?,
            );
            start = index + 1;
        }
    }
    if start < units.len() {
        values.push(
            String::from_utf16(&units[start..])
                .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?,
        );
    }
    Ok(values)
}

#[derive(Debug, thiserror::Error)]
pub enum RegistryProbeError {
    #[error("registry probing is unavailable: {0}")]
    Unavailable(String),
    #[error("registry probing is unsupported: {0}")]
    Unsupported(String),
    #[error("registry restoration conflict: {0}")]
    Conflict(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_paths_require_a_supported_hive_and_non_empty_key() {
        assert_eq!(
            split_registry_path(r"HKCU\Software\Example").expect("path should parse"),
            ("HKCU", r"Software\Example")
        );
        assert!(split_registry_path(r"HKCU\").is_err());
        assert!(split_registry_path(r"HKEY_CURRENT_USER\Software").is_err());
    }

    #[test]
    fn malformed_snapshot_is_rejected_instead_of_treated_as_missing() {
        let malformed = RegistryState {
            hive: "HKCU".to_owned(),
            key: r"Software\Example".to_owned(),
            value_name: "Setting".to_owned(),
            existed: false,
            kind: Some(RegistryKind::DWord),
            value: Some(RegistryData::U32(1)),
            observed_at_unix_ms: 1,
        };
        assert!(WindowsRegistry.restore(&malformed).is_err());
    }

    #[test]
    fn only_not_found_is_converted_to_an_absent_value() {
        let absent = read_error_state(
            std::io::Error::from(std::io::ErrorKind::NotFound),
            "HKCU",
            "Software\\WinOpt",
            "Setting",
        )
        .expect("not-found should become an absent snapshot");
        assert!(!absent.existed);
        assert!(matches!(
            read_error_state(
                std::io::Error::from(std::io::ErrorKind::PermissionDenied),
                "HKCU",
                "Software\\WinOpt",
                "Setting",
            ),
            Err(RegistryProbeError::Unavailable(_))
        ));
    }

    #[test]
    fn registry_inventory_preserves_not_found_state() {
        let value = RegistryValueInventory {
            key_path: r"HKLM\Software\Example".to_owned(),
            value_name: "Setting".to_owned(),
            data: None,
            status: ProbeStatus::NotFound,
            observed_at_unix_ms: Some(12),
            reason: None,
        };
        assert_eq!(value.status, ProbeStatus::NotFound);
        assert!(value.data.is_none());
    }

    #[cfg(windows)]
    mod windows_tests {
        use super::*;
        use winreg::RegKey;

        struct TemporaryHkcuKey {
            path: String,
        }

        impl TemporaryHkcuKey {
            fn new() -> Self {
                let suffix = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("test system clock should be after the Unix epoch")
                    .as_nanos();
                Self {
                    path: format!(
                        "Software\\WinOptTests\\registry-{}-{suffix}",
                        std::process::id()
                    ),
                }
            }
        }

        impl Drop for TemporaryHkcuKey {
            fn drop(&mut self) {
                let result =
                    RegKey::predef(winreg::enums::HKEY_CURRENT_USER).delete_subkey_all(&self.path);
                if let Err(error) = result
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    eprintln!("failed to remove temporary test key {}: {error}", self.path);
                }
            }
        }

        #[test]
        fn missing_value_is_distinguished_from_read_error() {
            let fixture = TemporaryHkcuKey::new();
            let (key, _) = RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
                .create_subkey(&fixture.path)
                .expect("temporary HKCU key should be created");
            drop(key);
            let missing = WindowsRegistry
                .inspect("HKCU", &fixture.path, "absent")
                .expect("missing value should be reported, not treated as a read error");
            assert!(!missing.existed);
            assert!(
                WindowsRegistry
                    .inspect("INVALID", &fixture.path, "absent")
                    .is_err()
            );
        }

        #[test]
        fn refuses_restore_when_current_value_conflicts_with_expected_temporary_value() {
            let fixture = TemporaryHkcuKey::new();
            let registry = WindowsRegistry;
            registry
                .set("HKCU", &fixture.path, "Conflict", &RegistryData::U32(7))
                .expect("initial test value should be written");
            let snapshot = registry
                .inspect("HKCU", &fixture.path, "Conflict")
                .expect("initial test value should be read");
            registry
                .set("HKCU", &fixture.path, "Conflict", &RegistryData::U32(8))
                .expect("temporary test value should be written");
            registry
                .set("HKCU", &fixture.path, "Conflict", &RegistryData::U32(9))
                .expect("conflicting test value should be written");
            assert!(matches!(
                registry.restore_if_unchanged(&snapshot, &RegistryData::U32(8)),
                Err(RegistryProbeError::Conflict(_))
            ));
            let current = registry
                .inspect("HKCU", &fixture.path, "Conflict")
                .expect("conflicting value should remain readable");
            assert_eq!(current.value, Some(RegistryData::U32(9)));
        }

        #[test]
        fn restores_each_supported_registry_value_type_and_other_raw_value() {
            let fixture = TemporaryHkcuKey::new();
            let registry = WindowsRegistry;
            let values = [
                RegistryData::String("text".to_owned()),
                RegistryData::ExpandString("%TEMP%\\winopt".to_owned()),
                RegistryData::U32(u32::MAX),
                RegistryData::U64(u64::MAX),
                RegistryData::Binary(vec![0, 1, 127, 255]),
                RegistryData::MultiString(vec!["first".to_owned(), "second".to_owned()]),
                RegistryData::Other {
                    type_code: winreg::enums::REG_NONE as u32,
                    bytes: vec![4, 5, 6],
                },
            ];
            for (index, original_value) in values.iter().enumerate() {
                let name = format!("Value{index}");
                registry
                    .set("HKCU", &fixture.path, &name, original_value)
                    .expect("test registry value should be written");
                let snapshot = registry
                    .inspect("HKCU", &fixture.path, &name)
                    .expect("test registry value should be read");
                assert_eq!(snapshot.value.as_ref(), Some(original_value));
                registry
                    .set("HKCU", &fixture.path, &name, &RegistryData::U32(42))
                    .expect("test value should be changed before restoration");
                registry
                    .restore(&snapshot)
                    .expect("original test value should be restored");
                let restored = registry
                    .inspect("HKCU", &fixture.path, &name)
                    .expect("restored value should be readable");
                assert_eq!(restored.existed, snapshot.existed);
                assert_eq!(restored.kind, snapshot.kind);
                assert_eq!(restored.value, snapshot.value);
            }
        }
    }
}
