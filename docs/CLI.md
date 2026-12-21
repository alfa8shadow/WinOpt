# WinOpt CLI

All mutation commands require explicit approval.

```powershell
cargo run -p winopt-diag
cargo run -p winopt-diag -- --json
cargo run -p winopt-diag -- --presentmon-status
cargo run -p winopt-diag -- --processes
cargo run -p winopt-diag -- --candidates
cargo run -p winopt-diag -- --power-status
cargo run -p winopt-diag -- --benchmark .\capture.csv
cargo run -p winopt-diag -- --automatic-status --enabled --policy low-risk
cargo run -p winopt-diag -- --automatic-run --enabled --approved --policy low-risk
```

Automatic run does not change settings until real baseline/changed benchmark
evidence is provided. Without valid measurements it reports
`inconclusive-no-measured-change`.

Power-plan changes:

```powershell
cargo run -p winopt-diag -- --power-set <GUID> --approved --database .\winopt.db
cargo run -p winopt-diag -- --power-restore <transaction-id> --approved --database .\winopt.db
```

Registry changes:

```powershell
cargo run -p winopt-diag -- --registry-status HKCU <key> <value>
cargo run -p winopt-diag -- --registry-set HKCU <key> <value> dword <number> --approved --database .\winopt.db
cargo run -p winopt-diag -- --registry-restore <transaction-id> --approved --database .\winopt.db
```

PresentMon capture requires an elevated shell for ETW capture:

```powershell
cargo run -p winopt-diag -- --capture-presentmon `
  --executable "C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe" `
  --output .\capture.csv --process-id <pid> --timed 60
```
