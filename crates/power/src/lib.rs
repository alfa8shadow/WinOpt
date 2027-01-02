pub mod boost;
pub mod epp;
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

pub const BALANCED_GUID: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";

pub fn resolve_target(value: &str) -> &str {
    if value.trim().eq_ignore_ascii_case("balanced") {
        BALANCED_GUID
    } else {
        value.trim()
    }
}

impl PowerPlanState {
    pub fn installed(&self, guid: &str) -> Option<&PowerPlan> {
        self.plans
            .iter()
            .find(|p| p.guid.eq_ignore_ascii_case(guid))
    }
}

#[cfg(windows)]
mod native {
    use super::PowerPlan;
    use windows::Win32::{
        Foundation::{ERROR_NO_MORE_ITEMS, HLOCAL, LocalFree},
        System::Power::{
            ACCESS_SCHEME, PowerEnumerate, PowerGetActiveScheme, PowerReadFriendlyName,
        },
    };
    use windows::core::GUID;

    fn id(guid: GUID) -> String {
        format!("{guid:?}").to_ascii_lowercase()
    }

    pub(super) fn active() -> Option<String> {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: Windows returns a LocalAlloc-owned GUID on success.
        #[expect(
            unsafe_code,
            reason = "read and free the Windows-owned power scheme GUID"
        )]
        unsafe {
            PowerGetActiveScheme(None, &mut ptr).ok().ok()?;
            let guid = ptr.as_ref().copied()?;
            let _ = LocalFree(Some(HLOCAL(ptr.cast())));
            Some(id(guid))
        }
    }

    pub(super) fn plans() -> Option<Vec<PowerPlan>> {
        let mut plans = Vec::new();
        for index in 0..u32::MAX {
            let mut guid = GUID::default();
            let mut size = size_of::<GUID>() as u32;
            // SAFETY: both output buffers are aligned, with capacity supplied in bytes.
            #[expect(unsafe_code, reason = "enumerate Windows power scheme GUIDs")]
            let status = unsafe {
                PowerEnumerate(
                    None,
                    None,
                    None,
                    ACCESS_SCHEME,
                    index,
                    Some(std::ptr::addr_of_mut!(guid).cast()),
                    &mut size,
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                return (!plans.is_empty()).then_some(plans);
            }
            if status.is_err() || size != size_of::<GUID>() as u32 {
                return None;
            }
            let mut name = [0u16; 512];
            let mut bytes = size_of_val(&name) as u32;
            // SAFETY: the UTF-16 buffer and scheme GUID live through the synchronous call.
            #[expect(
                unsafe_code,
                reason = "read the Windows power scheme name into a bounded buffer"
            )]
            unsafe {
                PowerReadFriendlyName(
                    None,
                    Some(&guid),
                    None,
                    None,
                    Some(name.as_mut_ptr().cast()),
                    &mut bytes,
                )
                .ok()
                .ok()?;
            }
            let units = name.get(..bytes as usize / 2)?;
            plans.push(PowerPlan {
                guid: id(guid),
                name: String::from_utf16_lossy(units)
                    .trim_end_matches('\0')
                    .to_owned(),
                active: false,
            });
        }
        None
    }
}

pub fn active_guid() -> Result<String, PowerError> {
    #[cfg(windows)]
    if let Some(guid) = native::active() {
        return Ok(guid);
    }
    parse_guid_line(&run_powercfg(&["/getactivescheme"])?)
        .ok_or_else(|| PowerError::Parse("missing active scheme".into()))
}

fn installed_plans() -> Result<Vec<PowerPlan>, PowerError> {
    #[cfg(windows)]
    if let Some(plans) = native::plans() {
        return Ok(plans);
    }
    Ok(parse_plan_list(&run_powercfg(&["/list"])?))
}

pub fn get_state() -> Result<PowerPlanState, PowerError> {
    let mut plans = installed_plans()?;
    let active_guid = Some(active_guid()?);
    for plan in &mut plans {
        plan.active = active_guid.as_deref() == Some(plan.guid.as_str());
    }
    Ok(PowerPlanState { plans, active_guid })
}

pub fn is_scheme_guid(guid: &str) -> bool {
    guid.len() == 36 && parse_guid(guid).is_some()
}

pub fn set_active(guid: &str) -> Result<(), PowerError> {
    if !is_scheme_guid(guid) {
        return Err(PowerError::Parse("invalid power plan GUID".to_owned()));
    }
    let output = run_powercfg(&["/setactive", guid])?;
    if !active_guid()?.eq_ignore_ascii_case(guid) {
        return Err(PowerError::Command(format!(
            "powercfg accepted the command but active plan verification failed: {}",
            output.trim()
        )));
    }
    Ok(())
}

fn run_powercfg(args: &[&str]) -> Result<String, PowerError> {
    let mut command = Command::new("powercfg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let output = command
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

    #[cfg(windows)]
    #[test]
    #[ignore = "read-only check against live Windows power schemes"]
    fn native_matches_powercfg() {
        let guid = native::active().unwrap();
        assert_eq!(
            Some(guid.clone()),
            parse_guid_line(&run_powercfg(&["/getactivescheme"]).unwrap())
        );
        let mut ids = native::plans()
            .unwrap()
            .into_iter()
            .map(|plan| plan.guid)
            .collect::<Vec<_>>();
        let mut expected = parse_plan_list(&run_powercfg(&["/list"]).unwrap())
            .into_iter()
            .map(|plan| plan.guid)
            .collect::<Vec<_>>();
        ids.sort();
        expected.sort();
        assert_eq!(ids, expected);
        assert!(ids.contains(&guid));
    }

    #[test]
    fn balanced_uses_identity_even_when_renamed() {
        let mut state = PowerPlanState {
            plans: parse_plan_list("GUID: 8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c (Balanced)"),
            active_guid: None,
        };
        let target = resolve_target(" BALANCED ");
        assert!(state.installed(target).is_none());
        state.plans.extend(parse_plan_list(&format!(
            "GUID: {BALANCED_GUID} (Custom) *"
        )));
        assert!(state.installed(target).unwrap().active);
        assert_eq!(resolve_target("balanced-gaming"), "balanced-gaming");
    }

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
