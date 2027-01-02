//! Balanced AC PERFBOOSTMODE. Index 2 may behave like 1 on autonomous CPPC.
//! https://learn.microsoft.com/windows-hardware/customize/power-settings/options-for-perf-state-engine-perfboostmode
use super::{BALANCED_GUID, PowerError, active_guid, run_powercfg, set_active};

/// Composite journal values are [PERFEPP, PERFBOOSTMODE] in that order.
pub const KEY: &str = "power.balanced.processor.epp_boost.ac";
const PROCESSOR: &str = "54533251-82be-4824-96c1-47b60b740d00";
const BOOST: &str = "be337238-0d82-4146-a960-4f3749d470c7";

fn parse(text: &str) -> Result<u8, PowerError> {
    let invalid = || PowerError::Parse("unsupported Balanced PERFBOOSTMODE output".into());
    let ids: Vec<_> = text.lines().filter_map(super::parse_guid_line).collect();
    if ids != [BALANCED_GUID, PROCESSOR, BOOST] {
        return Err(invalid());
    }
    // Require a contiguous list of supported indexes, including all profile
    // targets. Higher indexes may be restored only as a saved original.
    let mut modes = Vec::new();
    let mut current = Vec::new();
    for token in text
        .lines()
        .filter_map(|line| line.split_whitespace().last())
    {
        if let Some(hex) = token.strip_prefix("0x") {
            current.push(u8::from_str_radix(hex, 16).map_err(|_| invalid())?);
        } else if token.len() == 3 && token.bytes().all(|c| c.is_ascii_digit()) {
            modes.push(token.parse::<u8>().map_err(|_| invalid())?);
        }
    }
    match current.as_slice() {
        [ac, dc]
            if (3..=7).contains(&modes.len())
                && modes.iter().copied().eq(0..modes.len() as u8)
                && modes.contains(ac)
                && modes.contains(dc) =>
        {
            Ok(*ac)
        }
        _ => Err(invalid()),
    }
}

pub fn read() -> Result<u8, PowerError> {
    parse(&run_powercfg(&["/qh", BALANCED_GUID, PROCESSOR, BOOST])?)
}

pub fn write(value: u8) -> Result<(), PowerError> {
    if value > 6 {
        return Err(PowerError::Parse("PERFBOOSTMODE outside 0..6".into()));
    }
    run_powercfg(&[
        "/setacvalueindex",
        BALANCED_GUID,
        PROCESSOR,
        BOOST,
        &value.to_string(),
    ])?;
    if active_guid()?.eq_ignore_ascii_case(BALANCED_GUID) {
        set_active(BALANCED_GUID)?;
    }
    Ok(())
}

#[test]
fn accepts_only_unambiguous_advertised_modes_and_ac_dc_pair() {
    let text = format!(
        "Plan {BALANCED_GUID}\nGroup {PROCESSOR}\nSetting {BOOST}\nIndex 000\nIndex 001\nIndex 002\nсеть 0x00000002\nбатарея 0x00000000"
    );
    assert_eq!(parse(&text).unwrap(), 2);
    for invalid in [
        text.replace(BOOST, PROCESSOR),
        text.replace("001", "003"),
        text.replace("0x00000002", "0x00000006"),
        text.replace("0x00000000", ""),
        format!("{text}\nextra 0x00000002"),
    ] {
        assert!(parse(&invalid).is_err());
    }
}

#[cfg(windows)]
#[test]
#[ignore = "read-only check of live Windows power scheme"]
fn read_live_boost() {
    println!("Balanced AC PERFBOOSTMODE = {}", read().unwrap());
}
