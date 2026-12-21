use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Availability {
    Available,
    Unavailable,
    Unsupported,
    NotProbed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    pub id: String,
    pub availability: Availability,
    pub read_only_probe: bool,
    pub system_mutation_implemented: bool,
    pub reason: Option<String>,
}

pub fn foundation_capabilities() -> Vec<Capability> {
    vec![
        Capability {
            id: "hardware-detection".to_string(),
            availability: if cfg!(target_os = "windows") {
                Availability::Available
            } else {
                Availability::Unsupported
            },
            read_only_probe: true,
            system_mutation_implemented: false,
            reason: if cfg!(target_os = "windows") {
                None
            } else {
                Some("Windows-specific detection is unavailable on this target".to_string())
            },
        },
        Capability {
            id: "system-setting-change".to_string(),
            availability: Availability::Unsupported,
            read_only_probe: false,
            system_mutation_implemented: false,
            reason: Some("System mutation is not implemented".to_string()),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_changes_are_disabled_by_default() {
        let setting_change = foundation_capabilities()
            .into_iter()
            .find(|item| item.id == "system-setting-change")
            .expect("setting-change capability should exist");
        assert_eq!(setting_change.availability, Availability::Unsupported);
        assert!(!setting_change.system_mutation_implemented);
    }

    #[test]
    fn not_probed_is_distinct_from_unavailable() {
        assert_ne!(Availability::NotProbed, Availability::Unavailable);
    }
}
