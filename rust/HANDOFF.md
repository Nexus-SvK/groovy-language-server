# Handoff

Load the `rust-anything` skill (whole-app flow), then read [MAP.md](MAP.md),
[DECISIONS.md](DECISIONS.md) (ADR-001 to ADR-025), [GLOSSARY.md](GLOSSARY.md) and the
[research/](research/) file for the unit you claim.

## Where the port stands (2026-12-17)

- Units 0 to 12 are done: the server in rust/app runs without Java (ADR-025) and replays all 90
  recorded sessions (`cargo test` in rust/app runs that replay). The Java server stays as the
  reference and for recording sessions.
- Not settled: `rust-anything obligations . --check` still lists 48 open items (42 Java static
  methods as "exports", 6 unattested families). They are the user's to waive or attest; nothing
  in the app's LSP contract depends on them.
- Known gaps (ADR-025): cases `nav.rs` does not model reply with an internal error instead of
  Java's answer: synthetic members Groovy generates, more than 31 nodes at a position, nested
  catch parameters, non-literal parameter defaults, `x.` with `new`/`class`/`this`/`super` on the
  next line (PENDING in both conformance tests).
- `rust/workspace/src/nav.rs` is the navigation core; `GROOVYLS_NAV_DEBUG=1` prints where it gave
  up, `GROOVYLS_SHOW=<session>` prints the answers `tests/sessions.rs` compares.
- When a new session shows the mirror's AST differs from Java's, fix the resolver and regenerate
  the oracle (ADR-021): `python3 -I rust/resolve/oracle/corpus.py`, then
  `bash rust/resolve/oracle/build.sh`, then `cargo test` in rust/resolve.
- Sessions are recorded from the Java server on Temurin 21 (ADR-014). `sessions.py` deletes every
  `Manual.*` file, recordings included: record all sessions again after running it.
- Java probes: a small Java program on the server's jar (as rust/resolve/oracle/ResolveDump.java
  does) can call `ASTNodeVisitor`, `GroovyASTUtils` or the compilation unit directly; that is how
  ADR-022's identity rules and ADR-025's diagnostics rules were found.
- Next: settle the obligation registry with the user; then offer a reshape pass (one change at a
  time, replay after each) and a check on live traffic (`rust-anything app shadow`).

## How to check

The commands are in MAP.md under "Recorded sessions" and "The server".
