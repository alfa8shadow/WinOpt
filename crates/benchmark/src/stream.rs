//! Scope descriptive summaries to a single presentation stream. Raw imports
//! remain available for inspection, including files with several applications.
use super::{BenchmarkError, find_json_value, missing};
use std::borrow::Cow;

pub(super) struct Selection<'a> {
    pid: Option<u32>,
    chain: Option<&'a str>,
    first: Option<Identity>,
}

struct Identity {
    pid: Option<u32>,
    application: Option<String>,
    chain: Option<String>,
}

fn same(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    }
}

impl<'a> Selection<'a> {
    pub fn new(pid: Option<u32>, chain: Option<&'a str>) -> Result<Self, BenchmarkError> {
        if pid == Some(0) || chain.is_some_and(missing) {
            return Err(BenchmarkError::InvalidFrame(
                "expected positive PID and nonempty swap chain".into(),
            ));
        }
        Ok(Self {
            pid,
            chain: chain.map(str::trim),
            first: None,
        })
    }

    pub fn accepts(
        &mut self,
        pid: Option<&str>,
        app: Option<&str>,
        chain: Option<&str>,
    ) -> Result<bool, BenchmarkError> {
        let pid = pid
            .map(|v| {
                v.trim()
                    .parse::<u32>()
                    .map_err(|_| BenchmarkError::InvalidFrame("invalid ProcessID".into()))
            })
            .transpose()?;
        if self.pid.is_some() && self.pid != pid {
            return Ok(false);
        }
        let chain = chain.map(str::trim).filter(|v| !missing(v));
        if self.chain.is_some() && !same(self.chain, chain) {
            return Ok(false);
        }
        let app = app.map(str::trim).filter(|v| !missing(v));
        let first = self.first.get_or_insert_with(|| Identity {
            pid,
            application: app.map(str::to_owned),
            chain: chain.map(str::to_owned),
        });
        if pid != first.pid || !same(app, first.application.as_deref()) {
            return Err(BenchmarkError::InvalidFrame("multiple processes or application names. Select one --process-id or record one game".into()));
        }
        if !same(chain, first.chain.as_deref()) {
            return Err(BenchmarkError::InvalidFrame(
                "multiple swap chains. Select --process-id and --swap-chain from the recording"
                    .into(),
            ));
        }
        Ok(true)
    }

    pub fn accepts_json(
        &mut self,
        row: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<bool, BenchmarkError> {
        let id = |aliases: &[&str]| -> Result<Option<Cow<'_, str>>, BenchmarkError> {
            match find_json_value(row, aliases) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(s)) => Ok(Some(Cow::Borrowed(s))),
                Some(n) if n.is_u64() => Ok(Some(Cow::Owned(n.to_string()))),
                _ => Err(BenchmarkError::InvalidFrameRow),
            }
        };
        self.accepts(
            id(&["ProcessID", "PID"])?.as_deref(),
            id(&["Application"])?.as_deref(),
            id(&["SwapChainAddress", "SwapChain"])?.as_deref(),
        )
    }
}
