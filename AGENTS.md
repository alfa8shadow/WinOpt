# WinOpt Agent Rules

- This project targets Windows 11 x64 and is a Rust Cargo workspace.
- Do not apply undocumented registry, service, driver, power, VBS, Defender, or memory changes.
- Do not change Windows system settings without separate explicit user authorization.
- Implement reversible transactions and preserve original values before any supported setting change.
- Do not use fake data or report synthetic benchmark results as measured results.
- Do not add unsafe code, code injection, process injection, kernel hooks, or DLL injection.
- Keep user-process, service, and recovery responsibilities separated.
- Use typed errors and propagate failures; do not use `unwrap()` or `expect()` in system-call code.
- Preserve existing behavior and add focused tests for new behavior.
- Run `cargo fmt --check`, `cargo check --workspace`, and `cargo test --workspace` after each implementation stage.
