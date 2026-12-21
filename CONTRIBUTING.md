# Contributing to WinOpt

WinOpt welcomes platform-analysis and Windows systems contributions.

## Safety rules

- Never add undocumented registry, firmware, BIOS, EC, VBIOS or voltage changes.
- Never disable security infrastructure or essential services by default.
- Every setting change needs an original-value snapshot and exact rollback.
- Every claim of performance improvement needs measured evidence.
- Do not add synthetic telemetry or benchmark values.
- Third-party modules must not gain implicit process, registry or elevation rights.

## Development

```powershell
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
cargo build --workspace --release
```

Windows integration tests should be separated from portable unit tests. Describe
the exact OS build, hardware, privileges and rollback behavior in the pull request.
