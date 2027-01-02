//! Only the standard Balanced scheme's AC processor energy preference.
use super::{BALANCED_GUID, PowerError, active_guid, run_powercfg, set_active};

const PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
const EPP: &str = "36687f9e-e3a5-4dbf-b1dc-15eb381c6863";
const EPP1: &str = "36687f9e-e3a5-4dbf-b1dc-15eb381c6864";
pub const CLASS_KEY: &str = "power.balanced.processor.epp_classes.ac";
pub const KEY: &str = "power.balanced.processor.epp.ac";

/// Windows classes 0 (efficient) and 1 (performance). The performance
/// target is an upper bound: preserve a more responsive existing setting.
pub fn targets(single: u8, class1: Option<u8>, p_cap: Option<u8>) -> (u8, Option<u8>) {
    match (class1, p_cap) {
        (Some(old), Some(cap)) => (100, Some(old.min(cap))),
        _ => (single, class1.map(|_| single)),
    }
}

#[test]
fn split_only_when_requested_and_hybrid() {
    assert_eq!(targets(15, None, Some(15)), (15, None));
    assert_eq!(targets(25, Some(45), None), (25, Some(25)));
    assert_eq!(targets(15, Some(45), Some(15)), (100, Some(15)));
    assert_eq!(targets(15, Some(0), Some(15)), (100, Some(0)));
}

fn parse_setting(text: &str, setting: &str) -> Result<u8, PowerError> {
    let invalid = || PowerError::Parse("unsupported Balanced PERFEPP output".into());
    let ids: Vec<_> = text.lines().filter_map(super::parse_guid_line).collect();
    if ids != [BALANCED_GUID, PROCESSOR, setting] {
        return Err(invalid());
    }
    // Check the whole numeric layout before interpreting the AC/DC pair.
    let values = text
        .lines()
        .filter_map(|line| line.split_whitespace().last()?.strip_prefix("0x"))
        .map(|s| u32::from_str_radix(s, 16).map_err(|_| invalid()))
        .collect::<Result<Vec<_>, _>>()?;
    match values.as_slice() {
        [0, 100, 1, ac, dc] if *ac <= 100 && *dc <= 100 => Ok(*ac as u8),
        _ => Err(invalid()),
    }
}

pub fn read() -> Result<u8, PowerError> {
    read_setting(EPP)
}

pub fn read_class1() -> Result<u8, PowerError> {
    read_setting(EPP1)
}

fn read_setting(setting: &str) -> Result<u8, PowerError> {
    parse_setting(
        &run_powercfg(&["/qh", BALANCED_GUID, PROCESSOR, setting])?,
        setting,
    )
}

pub fn write(value: u8) -> Result<(), PowerError> {
    write_setting(EPP, value)
}

pub fn write_class1(value: u8) -> Result<(), PowerError> {
    write_setting(EPP1, value)
}

fn write_setting(setting: &str, value: u8) -> Result<(), PowerError> {
    if value > 100 {
        return Err(PowerError::Parse("EPP outside 0..100".into()));
    }
    run_powercfg(&[
        "/setacvalueindex",
        BALANCED_GUID,
        PROCESSOR,
        setting,
        &value.to_string(),
    ])?;
    // A user may have switched plans during a trial. Never switch them back.
    if active_guid()?.eq_ignore_ascii_case(BALANCED_GUID) {
        set_active(BALANCED_GUID)?;
    }
    Ok(())
}

#[test]
fn distinguishes_ac_from_battery_and_fails_closed_on_unknown_format() {
    let text = format!(
        "Plan {BALANCED_GUID}\nGroup {PROCESSOR}\nSetting {EPP}\nmin 0x00000000\nmax 0x00000064\nstep 0x00000001\nсеть 0x00000021\nбатарея 0x00000032"
    );
    let parse = |s: &str| parse_setting(s, EPP);
    assert_eq!(parse(&text).unwrap(), 33);
    let second = text.replace(EPP, EPP1).replace("0x00000021", "0x0000000f");
    assert_eq!(parse_setting(&second, EPP1).unwrap(), 15);
    assert!(parse(&second).is_err());
    assert!(parse_setting(&text, EPP1).is_err());
    assert!(write_class1(101).is_err());
    assert!(parse(&text.replace(EPP, PROCESSOR)).is_err());
    assert!(parse(&text.replace("0x00000021", "0x00000065")).is_err());
    assert!(parse(&format!("{text}\nextra 0x00")).is_err());
    assert!(parse(text.lines().take(7).collect::<Vec<_>>().join("\n").as_str()).is_err());
}
