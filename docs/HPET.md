# HPET and Timer Compatibility

## Status

HPET is not implemented as an automatic WinOpt optimization. It is a
documentation-only historical candidate.

## Mechanism

Windows timer behavior depends on platform firmware settings and the Windows
timer implementation. BIOS or OS settings may affect whether HPET is exposed
or preferred. HPET changes can have timing, compatibility and power effects.

## Safety

- Do not add automatic firmware or BIOS changes.
- Do not claim that a single desktop user's subjective improvement proves
  universal benefit.
- Do not disable ACPI/high-precision timer services indiscriminately.
- If a future platform-supported candidate is added, preserve exact firmware
  or OS state and require repeated A/A and A/B evidence.

## Missing evidence

There is no portable confirmed public implementation path for modern systems,
and no measured WinOpt baseline is available for HPET.
