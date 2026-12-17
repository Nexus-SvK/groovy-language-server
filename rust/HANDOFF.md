# Handoff

Load the `rust-anything` skill (whole-app flow), then read [MAP.md](MAP.md),
[DECISIONS.md](DECISIONS.md) (ADR-001 to ADR-021), [GLOSSARY.md](GLOSSARY.md) and the
[research/](research/) file for the unit you claim.

## Where the port stands (2026-12-17)

- Units 0 to 8 are done. Units 6 to 8 (symbols, definition and type definition, hover) are
  answered in Rust: the front door feeds every client message to the state mirror in
  `rust/workspace` and replaces Java's responses with the mirror's answers (ADR-019, ADR-020).
  Replay: 79/79; Java answers 488 of 8312 client messages.
- `rust/workspace/src/nav.rs` is the navigation core (node at a position, definition, type of an
  expression, overloads, members up the superclass chain, hover text). References and rename
  (unit 9) build on it. A `Fallback(line)` says where it left an answer to Java;
  `GROOVYLS_NAV_DEBUG=1` prints those lines, `GROOVYLS_SHOW=<session>` prints the answers
  `tests/sessions.rs` compares.
- When a new session shows the mirror's AST differs from Java's, fix the resolver and regenerate
  the oracle (ADR-021): `python3 -I rust/resolve/oracle/corpus.py`, then
  `bash rust/resolve/oracle/build.sh`, then `cargo test` in rust/resolve.
- Sessions are recorded on Temurin 21 (ADR-014); use `/usr/lib/jvm/temurin-21-jdk`.
  `sessions.py` deletes every `Manual.*` file, recordings included: record all sessions again
  after running it.
- Next: unit 9 (references, rename) on nav.rs. Units 10 and 11 close the mirror's known gap
  (ADR-019).

## How to check

The commands are in MAP.md under "Recorded sessions" and "Front door".
