# Security Policy

## Reporting

Do not publish private security findings in public issues. Use GitHub Security
Advisories for the repository once it is published.

## Scope

Report privilege escalation, unsafe external-process execution, rollback
bypass, profile import abuse, SQL or registry injection, and unintended system
modification.

## Project behavior

- System settings require explicit approval.
- Elevation is not silently requested.
- Security infrastructure is never disabled automatically.
- Profiles are data files, not executable modules.
- Telemetry is local and no network transmission is implemented.
