# Handoff

Load the `rust-anything` skill (whole-app flow), then read [MAP.md](MAP.md),
[DECISIONS.md](DECISIONS.md) (ADR-001 to ADR-020), [GLOSSARY.md](GLOSSARY.md) and the
[research/](research/) file for the unit you claim.

## Where the port stands (2026-12-17)

- Units 0 to 7 are done. Units 6 and 7 (symbols, definition and type definition) are answered in
  Rust: the front door feeds every client message to the state mirror in `rust/workspace` and
  replaces Java's responses with the mirror's answers (ADR-019, ADR-020). Replay: 77/77; Java
  answers 513 of 4557 client messages.
- `rust/workspace/src/nav.rs` is the navigation core (node at a position, definition, type of an
  expression, overloads, members up the superclass chain). Hover (unit 8) and references and
  rename (unit 9) build on it. A `Fallback(line)` says where it left an answer to Java;
  `GROOVYLS_NAV_DEBUG=1` prints those lines, `GROOVYLS_SHOW=<session>` prints the answers
  `tests/sessions.rs` compares.
- Sessions are recorded on Temurin 21 (ADR-014); use `/usr/lib/jvm/temurin-21-jdk`.
  `sessions.py` deletes every `Manual.*` file, recordings included: record all sessions again
  after running it.
- Next: unit 8 (hover) on nav.rs. Units 10 and 11 close the mirror's known gap (ADR-019).

## How to check

The commands are in MAP.md under "Recorded sessions" and "Front door".
