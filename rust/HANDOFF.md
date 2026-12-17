# Handoff

Load the `rust-anything` skill (whole-app flow), then read [MAP.md](MAP.md),
[DECISIONS.md](DECISIONS.md) (ADR-001 to ADR-014), [GLOSSARY.md](GLOSSARY.md) and the
[research/](research/) file for the unit you claim.

## Where the port stands (2026-12-16)

- Units 0 (recorder and replay) and 1 (front door) are done. Fallback rate: 100%. Every message
  still goes to the Java server; the front door replays 66/66 sessions.
- Sessions are recorded on Temurin 21 (ADR-014); use `/usr/lib/jvm/temurin-21-jdk` for the Java
  server in every record and replay.
- Units 2 (parser, rust/syntax), 3 (class-file reader, rust/classpath) and 4 (resolution,
  rust/resolve) are done; each is held to a Java oracle by `cargo test`. Next: unit 5
  (diagnostics), which must also match Groovy's syntax-error positions and messages (the parser
  reports tree-sitter's), then the feature units 6 to 11 on top of rust/resolve.

## How to check

The commands are in MAP.md under "Recorded sessions" and "Front door".
