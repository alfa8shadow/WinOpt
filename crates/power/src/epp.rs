//! Only the standard Balanced scheme's AC processor energy preference.
use super::{BALANCED_GUID, PowerError, active_guid, run_powercfg, set_active};

const PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
const EPP: &str = "36687f9e-e3a5-4dbf-b1dc-15eb381c6863";
pub const KEY: &str = "power.balanced.processor.epp.ac";

fn parse(text: &str) -> Result<u8, PowerError> {
    let invalid = || PowerError::Parse("unsupported Balanced PERFEPP output".into());
    let ids: Vec<_> = text.lines().filter_map(super::parse_guid_line).collect();
    if ids != [BALANCED_GUID, PROCESSOR, EPP] {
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
    parse(&run_powercfg(&["/qh", BALANCED_GUID, PROCESSOR, EPP])?)
}

pub fn write(value: u8) -> Result<(), PowerError> {
    if value > 100 {
        return Err(PowerError::Parse("EPP outside 0..100".into()));
    }
    run_powercfg(&[
        "/setacvalueindex",
        BALANCED_GUID,
        PROCESSOR,
        EPP,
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
    assert_eq!(parse(&text).unwrap(), 33);
    assert!(parse(&text.replace(EPP, PROCESSOR)).is_err());
    assert!(parse(&text.replace("0x00000021", "0x00000065")).is_err());
    assert!(parse(&format!("{text}\nextra 0x00")).is_err());
    assert!(parse(text.lines().take(7).collect::<Vec<_>>().join("\n").as_str()).is_err());
}
