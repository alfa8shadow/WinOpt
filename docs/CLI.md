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


## Повторяемый эксперимент с сохранением результатов

Запусти команду из PowerShell с повышенными правами. GUID кандидата нужно
явно выбрать из вывода \`--power-status\`; WinOpt не выбирает схему незаметно.

\`\`\`powershell
cargo run -p winopt-diag -- --experiment-run \`
  --presentmon "C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe" \`
  --process-name game.exe --candidate-power-plan <GUID> \`
  --timed 30 --repetitions 3 --capture-dir .\winopt-captures \`
  --approved --database .\winopt.db
\`\`\`

Вместо \`--process-name\` можно указать \`--process-id\`. Эксперимент выполняет
несколько исходных замеров, A/A-калибровку шума и несколько замеров с выбранной
схемой питания. Каждая сессия и итоговое решение сохраняются в SQLite. Принимается
только статистически подтверждённое улучшение; регрессия или неопределённый
результат приводят к попытке отката. Если схема питания изменилась независимо
во время эксперимента, WinOpt не перезаписывает это изменение.
