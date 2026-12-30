//! Keep comparison runs on the same presentation stream. Never persist raw addresses.
use super::{BenchmarkError, PresentMonFrameMetrics, find_header, parse_csv};
use csv::StringRecord;
use std::{cell::OnceCell, io::Read};

const FIELDS: [&str; 5] = [
    "PresentMode",
    "SyncInterval",
    "Runtime",
    "AllowsTearing",
    "FrameType",
];

#[derive(Default)]
pub struct TrialSeries(OnceCell<Stream>);

struct Stream {
    pid: u32,
    chain: Option<String>,
    clock: String,
    interval: String,
    presentation: [Option<String>; FIELDS.len()],
}

pub(super) struct Signature {
    columns: [Option<usize>; FIELDS.len()],
    values: [Option<String>; FIELDS.len()],
    seen: bool,
}

fn mismatch(field: &str) -> BenchmarkError {
    BenchmarkError::InvalidFrame(format!(
        "inconsistent {field} in comparison; repeat in the same display mode and scene"
    ))
}

impl Signature {
    pub(super) fn new(headers: &StringRecord) -> Self {
        Self {
            columns: FIELDS.map(|key| match key {
                "Runtime" => find_header(headers, &["PresentRuntime", "Runtime"]),
                _ => find_header(headers, &[key]),
            }),
            values: Default::default(),
            seen: false,
        }
    }
    pub(super) fn observe(&mut self, row: &StringRecord) -> Result<(), BenchmarkError> {
        for ((key, column), value) in FIELDS.iter().zip(self.columns).zip(&mut self.values) {
            let Some(i) = column else { continue };
            let text = row
                .get(i)
                .map(str::trim)
                .filter(|s| !super::missing(s))
                .ok_or_else(|| mismatch(key))?;
            if *key == "FrameType" && !text.eq_ignore_ascii_case("Application") {
                return Err(BenchmarkError::InvalidFrame(
                    "cannot compare generated or unknown frame types as application frames".into(),
                ));
            }
            if !value
                .get_or_insert_with(|| text.to_owned())
                .eq_ignore_ascii_case(text)
            {
                return Err(mismatch(key));
            }
        }
        self.seen = true;
        Ok(())
    }
}

/// Flag sustained loss of display evidence while presents continue. A single
/// long frame or a missing optional observation is never a scene classifier.
pub(super) fn check_display_continuity(
    metrics: &[PresentMonFrameMetrics],
) -> Result<(), BenchmarkError> {
    let mut missing_since = None;
    let mut previous = None;
    for m in metrics {
        let now = m.frame.timestamp_seconds;
        let observed = !m.frame.dropped
            && [
                m.until_displayed_ms,
                m.cpu_to_display_ms,
                m.between_display_change_ms,
            ]
            .into_iter()
            .flatten()
            .any(|v| v > 0.);
        if observed || previous.is_some_and(|last| now - last > 0.25) {
            missing_since = None;
        }
        if !observed && now - *missing_since.get_or_insert(now) >= 1. {
            return Err(BenchmarkError::InvalidFrame(
                "presents continued for at least one second without display timing. Check display tracking and repeat the same scene".into(),
            ));
        }
        previous = Some(now);
    }
    Ok(())
}

impl TrialSeries {
    /// Reuse one instance over baseline, control runs, candidates and confirmation.
    pub fn parse(
        &self,
        reader: impl Read,
        pid: u32,
    ) -> Result<Vec<PresentMonFrameMetrics>, BenchmarkError> {
        parse_csv(reader, Some(Some(pid)), Some(self), usize::MAX)
    }

    pub(super) fn bind(
        &self,
        headers: &StringRecord,
        clock: usize,
        interval: usize,
        signature: Signature,
        chain: Option<String>,
        pid: Option<u32>,
    ) -> Result<(), BenchmarkError> {
        if !signature.seen {
            return Err(BenchmarkError::MissingFrameRows);
        }
        let stream = Stream {
            pid: pid.ok_or(BenchmarkError::MissingField("ProcessID"))?,
            chain: chain.map(|v| v.to_ascii_lowercase()),
            clock: headers[clock].to_ascii_lowercase(),
            interval: headers[interval].to_ascii_lowercase(),
            presentation: signature
                .values
                .map(|v| v.map(|text| text.to_ascii_lowercase())),
        };
        let Some(first) = self.0.get() else {
            let _ = self.0.set(stream);
            return Ok(());
        };
        if first.pid != stream.pid {
            return Err(mismatch("ProcessID"));
        }
        if first.chain != stream.chain {
            return Err(mismatch("swap chain"));
        }
        if first.clock != stream.clock || first.interval != stream.interval {
            return Err(mismatch("frame timing source"));
        }
        for ((key, a), b) in FIELDS
            .iter()
            .zip(&first.presentation)
            .zip(&stream.presentation)
        {
            if a != b {
                return Err(mismatch(key));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const BASE: &str = "ProcessID,SwapChainAddress,TimeInSeconds,MsBetweenPresents,PresentMode,SyncInterval,Runtime,AllowsTearing\n7,0xAF,1,10,Flip,0,DXGI,1\n7,0xAF,2,10,Flip,0,DXGI,1\n";

    #[test]
    fn rejects_changed_display_conditions_and_timing_sources() {
        let series = TrialSeries::default();
        series.parse(BASE.as_bytes(), 7).unwrap();
        for other in [
            BASE.replace("0xAF", "0xCD"),
            BASE.replace("Flip", "Copy"),
            BASE.replacen("Flip", "Copy", 1),
            BASE.replace(",0,DXGI", ",1,DXGI"),
            BASE.replace("DXGI", "D3D9"),
            BASE.replace("AllowsTearing", "Other"),
            BASE.replace("MsBetweenPresents", "FrameTime"),
            BASE.replace("TimeInSeconds", "CPUStartTime"),
        ] {
            assert!(series.parse(other.as_bytes(), 7).is_err());
        }
        assert!(
            series
                .parse(BASE.replace("7,", "8,").as_bytes(), 8)
                .is_err()
        );
        series
            .parse(BASE.replace("0xAF", "0xaf").as_bytes(), 7)
            .unwrap();
    }
    #[test]
    fn incomplete_csv_never_binds_series_and_optional_columns_can_be_absent() {
        let series = TrialSeries::default();
        assert!(
            series
                .parse(BASE.replacen("Flip", "Copy", 1).as_bytes(), 7)
                .is_err()
        );
        let minimal = b"ProcessID,TimeInSeconds,MsBetweenPresents\n7,1,10\n";
        for _ in 0..2 {
            series.parse(&minimal[..], 7).unwrap();
        }
        assert!(series.parse(BASE.as_bytes(), 7).is_err());
    }
}
