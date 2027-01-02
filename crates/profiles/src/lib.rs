use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessObservation {
    pub process_id: u32,
    pub executable_path: String,
    pub observed_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameProfile {
    pub id: String,
    pub display_name: String,
    /// Exact executable path supplied by the profile owner; matching is case-insensitive.
    pub executable_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedProfile {
    pub profile_id: String,
    pub process_id: u32,
    pub observed_at_unix_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProfileKind {
    MaximumPerformance,
    BalancedGaming,
    LowLatency,
    Quiet,
    Custom,
}

pub const PROFILE_SCHEMA_VERSION: u32 = 1;

fn default_profile_schema_version() -> u32 {
    PROFILE_SCHEMA_VERSION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerformanceProfile {
    #[serde(default = "default_profile_schema_version")]
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub kind: ProfileKind,
    pub power_plan_guid: Option<String>,
    pub executable_paths: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileStoreError {
    #[error("profile I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("profile JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("profile data is invalid")]
    Invalid,
    #[error("profile schema version {0} is not supported (expected {PROFILE_SCHEMA_VERSION})")]
    UnsupportedVersion(u32),
}

/// Desktop exports must never replace a profile or another existing file.
pub fn create_profile(
    path: impl AsRef<Path>,
    profile: &PerformanceProfile,
) -> Result<(), ProfileStoreError> {
    use std::io::Write;
    let path = path.as_ref();
    validate_profile(profile)?;
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
    {
        return Err(ProfileStoreError::Invalid);
    }
    let bytes = serde_json::to_vec_pretty(profile)?;
    let mut file = fs::File::create_new(path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}

pub fn save_profile(
    path: impl AsRef<Path>,
    profile: &PerformanceProfile,
) -> Result<(), ProfileStoreError> {
    validate_profile(profile)?;
    let json = serde_json::to_vec_pretty(profile)?;
    fs::write(path, json)?;
    Ok(())
}

pub fn load_profile(path: impl AsRef<Path>) -> Result<PerformanceProfile, ProfileStoreError> {
    let json = fs::read(path)?;
    let profile: PerformanceProfile = serde_json::from_slice(&json)?;
    validate_profile(&profile)?;
    Ok(profile)
}

fn validate_profile(profile: &PerformanceProfile) -> Result<(), ProfileStoreError> {
    if profile.schema_version != PROFILE_SCHEMA_VERSION {
        return Err(ProfileStoreError::UnsupportedVersion(
            profile.schema_version,
        ));
    }
    if profile.id.trim().is_empty()
        || profile.name.trim().is_empty()
        || profile.id.chars().any(char::is_control)
        || profile.name.chars().any(char::is_control)
    {
        return Err(ProfileStoreError::Invalid);
    }
    if profile
        .power_plan_guid
        .as_deref()
        .is_some_and(|guid| !is_valid_guid(guid))
    {
        return Err(ProfileStoreError::Invalid);
    }

    let mut executable_paths = HashSet::with_capacity(profile.executable_paths.len());
    for path in &profile.executable_paths {
        let trimmed = path.trim();
        if trimmed.is_empty()
            || trimmed.chars().any(char::is_control)
            || !executable_paths.insert(trimmed.to_ascii_lowercase())
        {
            return Err(ProfileStoreError::Invalid);
        }
    }
    Ok(())
}

fn is_valid_guid(value: &str) -> bool {
    let parts: Vec<_> = value.split('-').collect();
    let expected_lengths = [8, 4, 4, 4, 12];
    parts.len() == expected_lengths.len()
        && parts.iter().zip(expected_lengths).all(|(part, expected)| {
            part.len() == expected && part.chars().all(|character| character.is_ascii_hexdigit())
        })
}

pub fn built_in_profiles() -> Vec<PerformanceProfile> {
    vec![
        PerformanceProfile {
            schema_version: PROFILE_SCHEMA_VERSION,
            id: "maximum-performance".to_owned(),
            name: "Maximum Performance".to_owned(),
            kind: ProfileKind::MaximumPerformance,
            power_plan_guid: Some("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".to_owned()),
            executable_paths: Vec::new(),
        },
        PerformanceProfile {
            schema_version: PROFILE_SCHEMA_VERSION,
            id: "balanced-gaming".to_owned(),
            name: "Balanced Gaming".to_owned(),
            kind: ProfileKind::BalancedGaming,
            power_plan_guid: Some("381b4222-f694-41f0-9685-ff5bb260df2e".to_owned()),
            executable_paths: Vec::new(),
        },
        PerformanceProfile {
            schema_version: PROFILE_SCHEMA_VERSION,
            id: "low-latency".to_owned(),
            name: "Low Latency".to_owned(),
            kind: ProfileKind::LowLatency,
            power_plan_guid: None,
            executable_paths: Vec::new(),
        },
        PerformanceProfile {
            schema_version: PROFILE_SCHEMA_VERSION,
            id: "quiet".to_owned(),
            name: "Quiet / Reduced Background Activity".to_owned(),
            kind: ProfileKind::Quiet,
            power_plan_guid: None,
            executable_paths: Vec::new(),
        },
    ]
}

/// Matches observations against explicit profiles. It does not enumerate, launch,
/// modify, or inject into processes.
pub fn detect_profiles(
    observations: &[ProcessObservation],
    profiles: &[GameProfile],
) -> Vec<DetectedProfile> {
    observations
        .iter()
        .flat_map(|process| {
            profiles
                .iter()
                .filter(move |profile| {
                    !profile.id.trim().is_empty()
                        && !profile.executable_path.trim().is_empty()
                        && !process.executable_path.trim().is_empty()
                        && profile
                            .executable_path
                            .eq_ignore_ascii_case(&process.executable_path)
                })
                .map(move |profile| DetectedProfile {
                    profile_id: profile.id.clone(),
                    process_id: process.process_id,
                    observed_at_unix_ms: process.observed_at_unix_ms,
                })
        })
        .collect()
}

/// Matches running process observations against the executable paths saved
/// in versioned performance profiles. This is detection only; it never applies
/// a profile or changes a Windows setting.
pub fn detect_performance_profiles(
    observations: &[ProcessObservation],
    profiles: &[PerformanceProfile],
) -> Vec<DetectedProfile> {
    observations
        .iter()
        .flat_map(|process| {
            profiles
                .iter()
                .filter(move |profile| {
                    profile
                        .executable_paths
                        .iter()
                        .any(|path| path.eq_ignore_ascii_case(&process.executable_path))
                })
                .map(move |profile| DetectedProfile {
                    profile_id: profile.id.clone(),
                    process_id: process.process_id,
                    observed_at_unix_ms: process.observed_at_unix_ms,
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_profile_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("winopt-profile-{}-{name}.json", std::process::id()))
    }

    #[test]
    fn desktop_export_only_creates_new_json_files() {
        let path = temporary_profile_path("create-only");
        let profiles = built_in_profiles();
        assert!(create_profile(path.with_extension("exe"), &profiles[0]).is_err());
        create_profile(&path, &profiles[0]).unwrap();
        assert!(create_profile(&path, &profiles[1]).is_err());
        assert_eq!(load_profile(&path).unwrap(), profiles[0]);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn legacy_profile_without_schema_version_loads_as_version_one() {
        let path = temporary_profile_path("legacy");
        let legacy = serde_json::json!({
            "id": "legacy-balanced",
            "name": "Legacy Balanced",
            "kind": "BalancedGaming",
            "power_plan_guid": "381b4222-f694-41f0-9685-ff5bb260df2e",
            "executable_paths": []
        });
        fs::write(
            &path,
            serde_json::to_vec(&legacy).expect("legacy profile serializes"),
        )
        .expect("legacy profile writes");

        let loaded = load_profile(&path).expect("legacy profiles remain compatible");
        let _ = fs::remove_file(&path);
        assert_eq!(loaded.schema_version, PROFILE_SCHEMA_VERSION);
        assert_eq!(loaded.id, "legacy-balanced");
    }

    #[test]
    fn profile_save_and_load_preserve_the_schema_version() {
        let path = temporary_profile_path("round-trip");
        let profile = built_in_profiles()
            .into_iter()
            .find(|profile| profile.id == "balanced-gaming")
            .expect("balanced built-in profile exists");
        save_profile(&path, &profile).expect("valid profile saves");
        let loaded = load_profile(&path).expect("saved profile loads");
        let _ = fs::remove_file(&path);

        assert_eq!(loaded, profile);
        assert_eq!(loaded.schema_version, PROFILE_SCHEMA_VERSION);
    }

    #[test]
    fn unsupported_schema_versions_are_rejected() {
        let path = temporary_profile_path("future-version");
        let mut profile = built_in_profiles().remove(0);
        profile.schema_version = PROFILE_SCHEMA_VERSION + 1;
        fs::write(
            &path,
            serde_json::to_vec(&profile).expect("future profile serializes"),
        )
        .expect("future profile writes");

        assert!(matches!(
            load_profile(&path),
            Err(ProfileStoreError::UnsupportedVersion(version))
                if version == PROFILE_SCHEMA_VERSION + 1
        ));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn malformed_power_guids_and_duplicate_executable_paths_are_rejected() {
        let mut profile = built_in_profiles().remove(0);
        profile.power_plan_guid = Some("not-a-guid".to_owned());
        assert!(matches!(
            validate_profile(&profile),
            Err(ProfileStoreError::Invalid)
        ));

        profile.power_plan_guid = None;
        profile.executable_paths = vec![
            r"C:\Games\Example\game.exe".to_owned(),
            r"c:\games\example\GAME.exe".to_owned(),
        ];
        assert!(matches!(
            validate_profile(&profile),
            Err(ProfileStoreError::Invalid)
        ));
    }

    #[test]
    fn performance_profile_detection_uses_exact_full_executable_paths() {
        let observations = [
            ProcessObservation {
                process_id: 21,
                executable_path: r"C:\Games\Example\game.exe".to_owned(),
                observed_at_unix_ms: 100,
            },
            ProcessObservation {
                process_id: 22,
                executable_path: r"C:\Games\Other\game.exe".to_owned(),
                observed_at_unix_ms: 101,
            },
        ];
        let profiles = [PerformanceProfile {
            schema_version: PROFILE_SCHEMA_VERSION,
            id: "example-game".to_owned(),
            name: "Example Game".to_owned(),
            kind: ProfileKind::BalancedGaming,
            power_plan_guid: None,
            executable_paths: vec![r"c:\games\example\GAME.exe".to_owned()],
        }];

        assert_eq!(
            detect_performance_profiles(&observations, &profiles),
            [DetectedProfile {
                profile_id: "example-game".to_owned(),
                process_id: 21,
                observed_at_unix_ms: 100,
            }]
        );
    }

    #[test]
    fn built_in_profiles_are_hardware_guided_not_hardcoded_as_applied() {
        let profiles = built_in_profiles();
        assert_eq!(profiles.len(), 4);
        assert!(profiles.iter().all(|profile| !profile.id.is_empty()));
        assert!(
            profiles
                .iter()
                .any(|profile| profile.kind == ProfileKind::MaximumPerformance)
        );
    }

    #[test]
    fn detection_requires_an_explicit_exact_executable_match() {
        let observations = [
            ProcessObservation {
                process_id: 12,
                executable_path: r"C:\Games\Sample\game.exe".to_owned(),
                observed_at_unix_ms: 30,
            },
            ProcessObservation {
                process_id: 13,
                executable_path: r"C:\Games\Other\game.exe".to_owned(),
                observed_at_unix_ms: 31,
            },
        ];
        let profiles = [GameProfile {
            id: "sample".to_owned(),
            display_name: "Sample".to_owned(),
            executable_path: r"c:\games\sample\GAME.exe".to_owned(),
        }];
        assert_eq!(
            detect_profiles(&observations, &profiles),
            [DetectedProfile {
                profile_id: "sample".to_owned(),
                process_id: 12,
                observed_at_unix_ms: 30,
            }]
        );
    }
}
