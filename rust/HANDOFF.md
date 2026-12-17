# Handoff

Load the `rust-anything` skill (whole-app flow), then read [MAP.md](MAP.md),
[DECISIONS.md](DECISIONS.md) (ADR-001 to ADR-031), [GLOSSARY.md](GLOSSARY.md) and the
[research/](research/) file for the unit you claim.

## Where the port stands (2026-12-17)

- Units 0 to 12 are done: the server in rust/app runs without Java (ADR-025) and replays all 90
  recorded sessions (`cargo test` in rust/app runs that replay). The Java server stays as the
  reference and for recording sessions.
- The port is done: `rust-anything obligations . --check` lists nothing (the user waived 42
  exports, ADR-027 to ADR-029, and attested 6 families, ADR-030), and the lift is proved by the
  90/90 session replay instead of `app lift`, which has no LSP front door (ADR-031).
- Reshape pass done: navigation split by provider (`rust/workspace/src/nav/`), typed replies
  (`Reply`), one cargo workspace (`rust/Cargo.toml`), typed node facts (`visitor::Facts`, ADR-026).
- Known gaps (ADR-025): cases `nav/` does not model reply with an internal error instead of
  Java's answer: synthetic members Groovy generates, more than 31 nodes at a position, nested
  catch parameters, non-literal parameter defaults, `x.` with `new`/`class`/`this`/`super` on the
  next line (PENDING in both conformance tests).
- `rust/workspace/src/nav/` is the navigation core; `GROOVYLS_NAV_DEBUG=1` prints where it gave
  up, `GROOVYLS_SHOW=<session>` prints the answers `tests/sessions.rs` compares.
- When a new session shows the mirror's AST differs from Java's, fix the resolver and regenerate
  the oracle (ADR-021): `python3 -I rust/resolve/oracle/corpus.py`, then
  `bash rust/resolve/oracle/build.sh`, then `cargo test` in rust/resolve.
- Sessions are recorded from the Java server on Temurin 21 (ADR-014). `sessions.py` deletes every
  `Manual.*` file, recordings included: record all sessions again after running it.
- Java probes: a small Java program on the server's jar (as rust/resolve/oracle/ResolveDump.java
  does) can call `ASTNodeVisitor`, `GroovyASTUtils` or the compilation unit directly; that is how
  ADR-022's identity rules and ADR-025's diagnostics rules were found.
- The VS Code extension type-checks and packages the Rust binary (see "VS Code extension" below).
- Next: keep up with upstream by recording new sessions from the Java server and replaying them
  (MAP.md).

## VS Code extension

`vscode-extension/` bundles `rust/target/release/groovy-language-server` (or `.exe`) as
`bin/groovy-language-server*` and starts it with `JAVA_HOME` set to the JDK it finds. Build:

    cargo build --release                    # in rust/
    npm ci                                   # in vscode-extension/
    npx tsc --noEmit -p .                    # type-check only (optional)
    ./gradlew build                          # webpack + copy binary + vsce package

The result is `vscode-extension/build/groovy-0.0.0.vsix`, with `extension/bin/groovy-language-server`
in it. Gradle needs a JDK to run. A `.vsix` holds only the binary for the platform it was built on.

## How to check

The commands are in MAP.md under "Recorded sessions" and "The server".
