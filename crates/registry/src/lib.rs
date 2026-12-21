use serde::{Deserialize, Serialize};
use std::process::Command;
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

impl WindowsRegistry {
    pub fn delete_state_value(
        &self,
        hive: &str,
        key: &str,
        value_name: &str,
    ) -> Result<(), RegistryProbeError> {
        let script = r#"
$hives=@{'HKCR'=[Microsoft.Win32.Registry]::ClassesRoot;'HKCU'=[Microsoft.Win32.Registry]::CurrentUser;'HKLM'=[Microsoft.Win32.Registry]::LocalMachine;'HKU'=[Microsoft.Win32.Registry]::Users}
$root=$hives[$Hive.ToUpperInvariant()]
if($null -eq $root){ throw "unsupported hive" }
$reg=$root.OpenSubKey($Key,$true)
if($null -ne $reg){ $reg.DeleteValue($Name,$false) }
"#;
        let script = format!(
            "$Hive=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n$Key=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n$Name=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n{}",
            base64(hive.as_bytes()),
            base64(key.as_bytes()),
            base64(value_name.as_bytes()),
            script
        );
        let encoded = encode_powershell(script);
        let output = run_powershell(&["-EncodedCommand", &encoded])?;
        if output.status.success() {
            Ok(())
        } else {
            Err(RegistryProbeError::Unavailable(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ))
        }
    }

    pub fn inspect(
        &self,
        hive: &str,
        key: &str,
        value_name: &str,
    ) -> Result<RegistryState, RegistryProbeError> {
        let key_path = format!("{hive}\\{key}");
        let reg_output = Command::new("reg.exe")
            .args(["query", &key_path, "/v", value_name])
            .output()
            .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?;
        if !reg_output.status.success() {
            let observed_at_unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?
                .as_millis() as u64;
            return Ok(RegistryState {
                hive: hive.to_ascii_uppercase(),
                key: key.to_owned(),
                value_name: value_name.to_owned(),
                existed: false,
                kind: None,
                value: None,
                observed_at_unix_ms,
            });
        }
        let reg_text = String::from_utf8(reg_output.stdout)
            .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?;
        let lower = reg_text.to_ascii_lowercase();
        if lower.contains("reg_dword") {
            let value = parse_reg_dword(&reg_text).ok_or_else(|| {
                RegistryProbeError::Unavailable("REG_DWORD value could not be parsed".to_owned())
            })?;
            let observed_at_unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?
                .as_millis() as u64;
            return Ok(RegistryState {
                hive: hive.to_ascii_uppercase(),
                key: key.to_owned(),
                value_name: value_name.to_owned(),
                existed: true,
                kind: Some(RegistryKind::DWord),
                value: Some(RegistryData::U32(value)),
                observed_at_unix_ms,
            });
        }
        let script = r#"
$hives = @{
 'HKCR'=[Microsoft.Win32.Registry]::ClassesRoot
 'HKCU'=[Microsoft.Win32.Registry]::CurrentUser
 'HKLM'=[Microsoft.Win32.Registry]::LocalMachine
 'HKU'=[Microsoft.Win32.Registry]::Users
}
$root=$hives[$Hive.ToUpperInvariant()]
if($null -eq $root){ throw "unsupported hive" }
$reg=$root.OpenSubKey($Key,$false)
if($null -eq $reg){ [pscustomobject]@{existed=$false;kind=$null;value=$null} | ConvertTo-Json -Compress; exit }
$names=$reg.GetValueNames()
if($Name -notin $names){ [pscustomobject]@{existed=$false;kind=$null;value=$null} | ConvertTo-Json -Compress; exit }
$kind=$reg.GetValueKind($Name)
$raw=$reg.GetValue($Name,$null,[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
$kindName=$kind.ToString()
$payload=$null
switch($kind){
 [Microsoft.Win32.RegistryValueKind]::DWord {$payload=@{u32=[uint32]$raw}}
 [Microsoft.Win32.RegistryValueKind]::QWord {$payload=@{u64=[uint64]$raw}}
 [Microsoft.Win32.RegistryValueKind]::String {$payload=@{string=[string]$raw}}
 [Microsoft.Win32.RegistryValueKind]::ExpandString {$payload=@{string=[string]$raw}}
 [Microsoft.Win32.RegistryValueKind]::Binary {$payload=@{binary=@([byte[]]$raw)}}
 [Microsoft.Win32.RegistryValueKind]::MultiString {$payload=@{strings=@([string[]]$raw)}}
 default {$payload=@{other=[Convert]::ToBase64String([byte[]]$raw)}}
}
[pscustomobject]@{existed=$true;kind=$kindName;value=$payload} | ConvertTo-Json -Compress -Depth 8
"#.replace("__HIVE__", &base64(hive.as_bytes()))
            .replace("__KEY__", &base64(key.as_bytes()))
            .replace("__NAME__", &base64(value_name.as_bytes()));
        let script = format!(
            "$Hive=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n$Key=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n$Name=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n{}",
            base64(hive.as_bytes()),
            base64(key.as_bytes()),
            base64(value_name.as_bytes()),
            script
        );
        let encoded = encode_powershell(script);
        let output = run_powershell(&["-EncodedCommand", &encoded])?;
        let text = String::from_utf8(output.stdout)
            .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?;
        parse_registry_state(hive, key, value_name, &text)
    }

    pub fn set(
        &self,
        hive: &str,
        key: &str,
        value_name: &str,
        proposed: &RegistryData,
    ) -> Result<(), RegistryProbeError> {
        let script = r#"
$hives=@{'HKCR'=[Microsoft.Win32.Registry]::ClassesRoot;'HKCU'=[Microsoft.Win32.Registry]::CurrentUser;'HKLM'=[Microsoft.Win32.Registry]::LocalMachine;'HKU'=[Microsoft.Win32.Registry]::Users}
$root=$hives[$Hive.ToUpperInvariant()]
if($null -eq $root){ throw "unsupported hive" }
$reg=$root.CreateSubKey($Key,$true)
switch($Kind){
'DWord' {$reg.SetValue($Name,[Convert]::ToUInt32($Payload),[Microsoft.Win32.RegistryValueKind]::DWord)}
'QWord' {$reg.SetValue($Name,[Convert]::ToUInt64($Payload),[Microsoft.Win32.RegistryValueKind]::QWord)}
'String' {$reg.SetValue($Name,$Payload,[Microsoft.Win32.RegistryValueKind]::String)}
'ExpandString' {$reg.SetValue($Name,$Payload,[Microsoft.Win32.RegistryValueKind]::ExpandString)}
'Binary' {$bytes=[Convert]::FromBase64String($Payload);$reg.SetValue($Name,$bytes,[Microsoft.Win32.RegistryValueKind]::Binary)}
'MultiString' {$items=ConvertFrom-Json -InputObject $Payload;$reg.SetValue($Name,[string[]]$items,[Microsoft.Win32.RegistryValueKind]::MultiString)}
default {throw "unsupported registry kind"}
}
"#;
        let (kind, payload) = match proposed {
            RegistryData::U32(value) => ("DWord", value.to_string()),
            RegistryData::U64(value) => ("QWord", value.to_string()),
            RegistryData::String(value) => ("String", value.clone()),
            RegistryData::ExpandString(value) => ("ExpandString", value.clone()),
            RegistryData::Binary(value) => ("Binary", base64(value)),
            RegistryData::MultiString(value) => (
                "MultiString",
                serde_json::to_string(value)
                    .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?,
            ),
            RegistryData::Other { .. } => {
                return Err(RegistryProbeError::Unsupported(
                    "exact Other registry values cannot be applied safely".to_owned(),
                ));
            }
        };
        let script = format!(
            "$Hive=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n$Key=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n$Name=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n$Kind='{}'\n$Payload=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{}'))\n{}",
            base64(hive.as_bytes()),
            base64(key.as_bytes()),
            base64(value_name.as_bytes()),
            kind,
            base64(payload.as_bytes()),
            script
        );
        let encoded = encode_powershell(script);
        let output = run_powershell(&["-EncodedCommand", &encoded])?;
        if output.status.success() {
            Ok(())
        } else {
            Err(RegistryProbeError::Unavailable(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ))
        }
    }

    pub fn restore(&self, state: &RegistryState) -> Result<(), RegistryProbeError> {
        if !state.existed {
            return self.delete_state_value(&state.hive, &state.key, &state.value_name);
        }
        match (&state.kind, &state.value) {
            (Some(_), Some(value)) => self.set(&state.hive, &state.key, &state.value_name, value),
            _ => Err(RegistryProbeError::Unavailable(
                "registry snapshot is incomplete".to_owned(),
            )),
        }
    }
}

impl WindowsRegistry {
    pub fn query_u32(
        &self,
        key_path: &str,
        value_name: &str,
    ) -> Result<Option<u32>, RegistryProbeError> {
        let output = Command::new("reg.exe")
            .args(["query", key_path, "/v", value_name])
            .output()
            .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.to_ascii_lowercase().contains("unable to find") {
                return Ok(None);
            }
            return Ok(None);
        }
        let text = String::from_utf8(output.stdout)
            .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?;
        parse_reg_dword(&text)
            .ok_or_else(|| {
                RegistryProbeError::Unavailable(
                    "reg.exe returned data without a parseable REG_DWORD value".to_owned(),
                )
            })
            .map(Some)
    }

    pub fn set_u32(
        &self,
        key_path: &str,
        value_name: &str,
        value: u32,
    ) -> Result<(), RegistryProbeError> {
        let output = Command::new("reg.exe")
            .args([
                "add",
                key_path,
                "/v",
                value_name,
                "/t",
                "REG_DWORD",
                "/d",
                &value.to_string(),
                "/f",
            ])
            .output()
            .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(RegistryProbeError::Unavailable(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ))
        }
    }

    pub fn delete_value(&self, key_path: &str, value_name: &str) -> Result<(), RegistryProbeError> {
        let output = Command::new("reg.exe")
            .args(["delete", key_path, "/v", value_name, "/f"])
            .output()
            .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(RegistryProbeError::Unavailable(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ))
        }
    }
}

impl RegistryProbe for WindowsRegistry {
    fn query_value(
        &self,
        key_path: &str,
        value_name: &str,
    ) -> Result<RegistryValueInventory, RegistryProbeError> {
        match self.query_u32(key_path, value_name)? {
            Some(value) => Ok(RegistryValueInventory {
                key_path: key_path.to_owned(),
                value_name: value_name.to_owned(),
                data: Some(RegistryData::U32(value)),
                status: ProbeStatus::Available,
                observed_at_unix_ms: Some(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?
                        .as_millis() as u64,
                ),
                reason: None,
            }),
            None => Ok(RegistryValueInventory {
                key_path: key_path.to_owned(),
                value_name: value_name.to_owned(),
                data: None,
                status: ProbeStatus::NotFound,
                observed_at_unix_ms: Some(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?
                        .as_millis() as u64,
                ),
                reason: None,
            }),
        }
    }
}

fn run_powershell(args: &[&str]) -> Result<std::process::Output, RegistryProbeError> {
    Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive"])
        .args(args)
        .output()
        .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))
        .and_then(|output| {
            if output.status.success() {
                Ok(output)
            } else {
                Err(RegistryProbeError::Unavailable(
                    String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                ))
            }
        })
}

fn encode_powershell(script: String) -> String {
    let mut utf16 = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(utf16)
}

fn base64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn parse_registry_state(
    hive: &str,
    key: &str,
    value_name: &str,
    text: &str,
) -> Result<RegistryState, RegistryProbeError> {
    let value: serde_json::Value = serde_json::from_str(text.trim())
        .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?;
    let existed = value
        .get("existed")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let observed_at_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| RegistryProbeError::Unavailable(error.to_string()))?
        .as_millis() as u64;
    if !existed {
        return Ok(RegistryState {
            hive: hive.to_ascii_uppercase(),
            key: key.to_owned(),
            value_name: value_name.to_owned(),
            existed: false,
            kind: None,
            value: None,
            observed_at_unix_ms,
        });
    }
    let kind_text = value
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| RegistryProbeError::Unavailable("registry kind was missing".to_owned()))?;
    let kind = match kind_text {
        "DWord" => RegistryKind::DWord,
        "QWord" => RegistryKind::QWord,
        "String" => RegistryKind::String,
        "ExpandString" => RegistryKind::ExpandString,
        "Binary" => RegistryKind::Binary,
        "MultiString" => RegistryKind::MultiString,
        _ => {
            return Err(RegistryProbeError::Unsupported(format!(
                "unsupported registry kind: {kind_text}"
            )));
        }
    };
    let payload = value.get("value").ok_or_else(|| {
        RegistryProbeError::Unavailable("registry payload was missing".to_owned())
    })?;
    let data = match kind {
        RegistryKind::DWord => RegistryData::U32(
            payload
                .get("u32")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| {
                    RegistryProbeError::Unavailable("REG_DWORD payload was invalid".to_owned())
                })? as u32,
        ),
        RegistryKind::QWord => RegistryData::U64(
            payload
                .get("u64")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| {
                    RegistryProbeError::Unavailable("REG_QWORD payload was invalid".to_owned())
                })?,
        ),
        RegistryKind::String => RegistryData::String(
            payload
                .get("string")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    RegistryProbeError::Unavailable("REG_SZ payload was invalid".to_owned())
                })?
                .to_owned(),
        ),
        RegistryKind::ExpandString => RegistryData::ExpandString(
            payload
                .get("string")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    RegistryProbeError::Unavailable("REG_EXPAND_SZ payload was invalid".to_owned())
                })?
                .to_owned(),
        ),
        RegistryKind::Binary => RegistryData::Binary(
            payload
                .get("binary")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| {
                    RegistryProbeError::Unavailable("REG_BINARY payload was invalid".to_owned())
                })?
                .iter()
                .filter_map(|item| item.as_u64().map(|value| value as u8))
                .collect(),
        ),
        RegistryKind::MultiString => RegistryData::MultiString(
            payload
                .get("strings")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| {
                    RegistryProbeError::Unavailable("REG_MULTI_SZ payload was invalid".to_owned())
                })?
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
        ),
    };
    Ok(RegistryState {
        hive: hive.to_ascii_uppercase(),
        key: key.to_owned(),
        value_name: value_name.to_owned(),
        existed: true,
        kind: Some(kind),
        value: Some(data),
        observed_at_unix_ms,
    })
}

fn parse_reg_dword(text: &str) -> Option<u32> {
    text.lines()
        .filter_map(|line| {
            let lower = line.to_ascii_lowercase();
            if lower.contains("reg_dword") {
                line.split_whitespace()
                    .find(|field| field.trim_start_matches("0x").len() == 8)
                    .and_then(|field| u32::from_str_radix(field.trim_start_matches("0x"), 16).ok())
                    .or_else(|| {
                        line.split_whitespace().last().and_then(|value| {
                            u32::from_str_radix(value.trim_start_matches("0x"), 16).ok()
                        })
                    })
            } else {
                None
            }
        })
        .next()
}

#[derive(Debug, thiserror::Error)]
pub enum RegistryProbeError {
    #[error("registry probing is unavailable: {0}")]
    Unavailable(String),
    #[error("registry probing is unsupported: {0}")]
    Unsupported(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_reg_dword_output() {
        let text =
            "HKEY_CURRENT_USER\\Software\\Example\n    AppCaptureEnabled    REG_DWORD    0x0";
        assert_eq!(parse_reg_dword(text), Some(0));
    }

    #[test]
    fn registry_inventory_preserves_unavailable_and_not_found_states() {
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
}
