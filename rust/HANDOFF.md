# Handoff

Load the `rust-anything` skill (whole-app flow), then read [MAP.md](MAP.md),
[DECISIONS.md](DECISIONS.md) (ADR-001 to ADR-022), [GLOSSARY.md](GLOSSARY.md) and the
[research/](research/) file for the unit you claim.

## Where the port stands (2026-12-17)

- Units 0 to 9 are done. Units 6 to 9 (symbols, definition and type definition, hover,
  references and rename) are answered in Rust: the front door feeds every client message to
  the state mirror in `rust/workspace` and replaces Java's responses with the mirror's answers
  (ADR-019, ADR-020, ADR-022). Replay: 83/83; Java answers 598 of 13039 client messages.
- `rust/workspace/src/nav.rs` is the navigation core (node at a position, definition, type of an
  expression, overloads, members up the superclass chain, hover text, references with Java's
  identity rules, rename). A `Fallback(line)` says where it left an answer to Java;
  `GROOVYLS_NAV_DEBUG=1` prints those lines, `GROOVYLS_SHOW=<session>` prints the answers
  `tests/sessions.rs` compares.
- When a new session shows the mirror's AST differs from Java's, fix the resolver and regenerate
  the oracle (ADR-021): `python3 -I rust/resolve/oracle/corpus.py`, then
  `bash rust/resolve/oracle/build.sh`, then `cargo test` in rust/resolve.
- Sessions are recorded on Temurin 21 (ADR-014); use `/usr/lib/jvm/temurin-21-jdk`.
  `sessions.py` deletes every `Manual.*` file, recordings included: record all sessions again
  after running it.
- Java probes: when a recording is not enough to tell why Java answers as it does, a small Java
  program on the server's jar (as rust/resolve/oracle/ResolveDump.java does) can call
  `ASTNodeVisitor` and `GroovyASTUtils` directly (that is how ADR-022's rules were found).
- Next: units 10 and 11 (completion, signature help), which also close the mirror's known gap
  (ADR-019).

## How to check

The commands are in MAP.md under "Recorded sessions" and "Front door".
