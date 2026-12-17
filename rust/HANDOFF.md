# Handoff

Load the `rust-anything` skill (whole-app flow), then read [MAP.md](MAP.md),
[DECISIONS.md](DECISIONS.md) (ADR-001 to ADR-019), [GLOSSARY.md](GLOSSARY.md) and the
[research/](research/) file for the unit you claim.

## Where the port stands (2026-12-17)

- Units 0 to 6 are done. Unit 6 (document and workspace symbols) is the first answered in Rust:
  the front door feeds every client message to the state mirror in `rust/workspace` and replaces
  Java's responses with the mirror's answers (ADR-019). Replay: 72/72; fallback rate 92%
  (518 of 562 client messages still answered by Java).
- Sessions are recorded on Temurin 21 (ADR-014); use `/usr/lib/jvm/temurin-21-jdk`.
- Next: unit 7 (definition, typeDefinition) as a provider over the mirror's node index, checked
  offline like `rust/workspace/tests/sessions.rs` and through the replay. Units 10 and 11 need
  `getNodeAtLineAndColumn`, which also closes the mirror's known gap (ADR-019).

## How to check

The commands are in MAP.md under "Recorded sessions" and "Front door".
