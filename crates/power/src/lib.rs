use serde::{Deserialize, Serialize};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerPlan {
    pub guid: String,
    pub name: String,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerPlanState {
    pub plans: Vec<PowerPlan>,
    pub active_guid: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum PowerError {
    #[error("powercfg failed: {0}")]
    Command(String),
    #[error("powercfg output could not be parsed: {0}")]
    Parse(String),
}

pub fn get_state() -> Result<PowerPlanState, PowerError> {
    let active_output = run_powercfg(&["/getactivescheme"])?;
    let active_guid = parse_guid_line(&active_output);
    let list_output = run_powercfg(&["/list"])?;
    let mut plans = parse_plan_list(&list_output);
    for plan in &mut plans {
        plan.active = active_guid.as_deref() == Some(plan.guid.as_str());
    }
    Ok(PowerPlanState { plans, active_guid })
}

pub fn set_active(guid: &str) -> Result<(), PowerError> {
    if guid.trim().is_empty() || parse_guid(guid).is_none() {
        return Err(PowerError::Parse("invalid power plan GUID".to_owned()));
    }
    let output = run_powercfg(&["/setactive", guid])?;
    let verify = get_state()?;
    if verify
        .active_guid
        .as_deref()
        .map(|value| value.eq_ignore_ascii_case(guid))
        != Some(true)
    {
        return Err(PowerError::Command(format!(
            "powercfg accepted the command but active plan verification failed: {}",
            output.trim()
        )));
    }
    Ok(())
}

fn run_powercfg(args: &[&str]) -> Result<String, PowerError> {
    let output = Command::new("powercfg")
        .args(args)
        .output()
        .map_err(|error| PowerError::Command(error.to_string()))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(PowerError::Command(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

fn parse_guid_line(text: &str) -> Option<String> {
    text.split_whitespace().find_map(parse_guid)
}

fn parse_guid(text: &str) -> Option<String> {
    let trimmed = text.trim_matches(|character| matches!(character, '(' | ')' | ':' | ',' | '*'));
    let fields: Vec<_> = trimmed.split('-').collect();
    let lengths = [8usize, 4, 4, 4, 12];
    if fields.len() != lengths.len() {
        return None;
    }
    let mut normalized = Vec::with_capacity(lengths.len());
    for (field, length) in fields.iter().zip(lengths) {
        if field.len() != length || !field.chars().all(|character| character.is_ascii_hexdigit()) {
            return None;
        }
        normalized.push(field.to_ascii_lowercase());
    }
    Some(normalized.join("-"))
}

fn parse_plan_list(text: &str) -> Vec<PowerPlan> {
    text.lines()
        .filter_map(|line| {
            let guid = line.split_whitespace().find_map(parse_guid)?;
            let name = line
                .split_once('(')
                .and_then(|(_, rest)| rest.rsplit_once(')'))
                .map(|(name, _)| name.trim())
                .unwrap_or("Unknown")
                .to_owned();
            Some(PowerPlan {
                guid,
                name,
                active: line.contains('*'),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_powercfg_plan_list() {
        let text = "Existing Power Schemes (* Active)\nGUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)\nGUID: 8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c  (High performance) *";
        let plans = parse_plan_list(text);
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0].name, "Balanced");
        assert_eq!(plans[1].guid, "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c");
    }

    #[test]
    fn rejects_guid_with_extra_or_missing_segments() {
        assert!(parse_guid("381b4222-f694-41f0-9685-ff5bb260df2e-extra").is_none());
        assert!(parse_guid("381b4222-f694-41f0-9685").is_none());
    }

    #[test]
    fn rejects_invalid_guid() {
        assert!(parse_guid("not-a-guid").is_none());
        assert_eq!(
            parse_guid("381B4222-F694-41F0-9685-FF5BB260DF2E"),
            Some("381b4222-f694-41f0-9685-ff5bb260df2e".to_owned())
        );
    }
}
