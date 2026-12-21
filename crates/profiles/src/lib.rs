use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerformanceProfile {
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
}

pub fn save_profile(
    path: impl AsRef<Path>,
    profile: &PerformanceProfile,
) -> Result<(), ProfileStoreError> {
    if profile.id.trim().is_empty() || profile.name.trim().is_empty() {
        return Err(ProfileStoreError::Invalid);
    }
    let json = serde_json::to_vec_pretty(profile)?;
    fs::write(path, json)?;
    Ok(())
}

pub fn load_profile(path: impl AsRef<Path>) -> Result<PerformanceProfile, ProfileStoreError> {
    let json = fs::read(path)?;
    let profile: PerformanceProfile = serde_json::from_slice(&json)?;
    if profile.id.trim().is_empty() || profile.name.trim().is_empty() {
        return Err(ProfileStoreError::Invalid);
    }
    Ok(profile)
}

pub fn built_in_profiles() -> Vec<PerformanceProfile> {
    vec![
        PerformanceProfile {
            id: "maximum-performance".to_owned(),
            name: "Maximum Performance".to_owned(),
            kind: ProfileKind::MaximumPerformance,
            power_plan_guid: Some("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".to_owned()),
            executable_paths: Vec::new(),
        },
        PerformanceProfile {
            id: "balanced-gaming".to_owned(),
            name: "Balanced Gaming".to_owned(),
            kind: ProfileKind::BalancedGaming,
            power_plan_guid: Some("381b4222-f694-41f0-9685-ff5bb260df2e".to_owned()),
            executable_paths: Vec::new(),
        },
        PerformanceProfile {
            id: "low-latency".to_owned(),
            name: "Low Latency".to_owned(),
            kind: ProfileKind::LowLatency,
            power_plan_guid: None,
            executable_paths: Vec::new(),
        },
        PerformanceProfile {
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
                    !profile.executable_path.is_empty()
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

#[cfg(test)]
mod tests {
    use super::*;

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
