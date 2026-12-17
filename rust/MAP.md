# Rust rework map

**Goal:** a standalone Rust language server for Groovy that behaves like the Java server in this
repo (see [DECISIONS.md](DECISIONS.md) ADR-001 to ADR-007), with the Java code kept as reference.

Start a session here, then read [HANDOFF.md](HANDOFF.md) when it exists, [RULES.md](RULES.md) and
[GLOSSARY.md](GLOSSARY.md). Claim a unit below before starting it.

## Decisions

| ADR | Title |
| --- | --- |
| [001](DECISIONS.md#adr-001-write-a-groovy-front-end-in-rust-instead-of-porting-the-java-units) | Write a Groovy front end in Rust |
| [002](DECISIONS.md#adr-002-prove-behavior-with-recorded-lsp-sessions) | Prove behavior with recorded LSP sessions |
| [003](DECISIONS.md#adr-003-equivalence-bar) | Equivalence bar |
| [004](DECISIONS.md#adr-004-keep-configuration-and-transport) | Keep configuration and transport |
| [005](DECISIONS.md#adr-005-feature-scope-is-frozen-until-cutover) | Feature scope frozen until cutover |
| [006](DECISIONS.md#adr-006-targets-and-packaging) | Targets and packaging |
| [007](DECISIONS.md#adr-007-checkpoints-and-cutover) | Checkpoints and cutover |
| [008](DECISIONS.md#adr-008-find-the-jdk-and-read-its-classes-in-rust) | Find the JDK and read its classes in Rust |
| [009](DECISIONS.md#adr-009-parse-with-tree-sitter-and-lower-to-a-groovy-shaped-ast) | Parse with tree-sitter, lower to a Groovy-shaped AST |
| [010](DECISIONS.md#adr-010-files-with-syntax-errors-behave-as-in-java-until-cutover) | Files with syntax errors behave as in Java |
| [011](DECISIONS.md#adr-011-known-bugs) | Known bugs |
| [012](DECISIONS.md#adr-012-lsp-stack) | LSP stack |
| [013](DECISIONS.md#adr-013-class-files) | Class files |
| [014](DECISIONS.md#adr-014-recordings-are-made-on-jdk-21) | Recordings are made on JDK 21 |
| [015](DECISIONS.md#adr-015-groovys-own-classes-come-from-a-generated-table) | Groovy's own classes come from a generated table |
| [016](DECISIONS.md#adr-016-member-order-of-reflection-backed-jdk-types-comes-from-a-recorded-table) | Member order of reflection-backed JDK types from a recorded table |
| [017](DECISIONS.md#adr-017-do-not-reproduce-groovys-crash-on-trait-and-default-method-implementations) | Do not reproduce Groovy's crash on trait/default-method implementations |
| [018](DECISIONS.md#adr-018-syntax-errors-come-from-a-port-of-groovys-own-grammar) | Syntax errors come from a port of Groovy's own grammar |
| [019](DECISIONS.md#adr-019-ported-units-answer-through-a-mirror-of-the-servers-state-java-still-sees-every-message) | Ported units answer through a mirror of the server's state |
| [020](DECISIONS.md#adr-020-navigation-answers-only-from-files-java-linked-and-from-facts-held-to-the-sessions) | Navigation answers only from files Java linked, and from facts held to the sessions |
| [021](DECISIONS.md#adr-021-resolver-gaps-that-navigation-finds-are-fixed-in-the-resolver-against-the-oracle) | Resolver gaps that navigation finds are fixed in the resolver, against the oracle |
| [022](DECISIONS.md#adr-022-references-follow-javas-object-identity-groovys-equals-quirks-included) | References follow Java's object identity, Groovy's equals quirks included |
| [023](DECISIONS.md#adr-023-the-mirror-replays-the-placeholder-edits-files-whose-ast-may-differ-go-to-java) | The mirror replays the placeholder edits; files whose AST may differ go to Java |
| [024](DECISIONS.md#adr-024-completion-follows-groovys-member-lists-and-javas-name-quirks) | Completion follows Groovy's member lists and Java's name quirks |
| [025](DECISIONS.md#adr-025-the-rust-server-answers-alone-errors-compare-by-code-and-message) | The Rust server answers alone; errors compare by code and message |

## Units

Order follows dependencies. Each feature unit is a checkpoint (ADR-007).

| # | Unit | Depends on | State |
| ---: | --- | --- | --- |
| 0 | Session recorder and replay (LSP framing, normalizer per ADR-003) | - | done 2026-12-16: 66 sessions (47 from JUnit, 19 hand-made), recorded on JDK 21; Java replays 66/66 twice |
| 1 | Front door: Rust LSP server on stdio, forwards every method to the Java server | 0 | done 2026-12-16: 66/66 replay, fallback rate 100% (493 of 493 messages) |
| 2 | Front end: parser and AST with positions | research | done 2026-12-16 (rust/syntax): 80/80 corpus files, 2,386/2,386 nodes match the Groovy 4.0.26 oracle; syntax-error positions left to unit 5 |
| 3 | Front end: class-file reader for JDK and classpath jars, class index | research | done 2026-12-16 (rust/classpath): matches the Groovy/ClassGraph oracle on Temurin 21 except member order of 78 reflection-backed classes and Groovy's own classes; see rust/classpath/DIFFERENCES.md |
| 4 | Front end: name and type resolution (to what CANONICALIZATION gives the providers) | 2, 3 | done 2026-12-16 (rust/resolve): 87/87 compared oracle cases match exactly, incl. generated inner-class and enum members; 1 case excluded by ADR-017 |
| 5 | Diagnostics (syntax and resolution errors) | 2, 4 | done 2026-12-17: syntax errors come from a port of Groovy's own grammar and ANTLR runtime (rust/grammar, ADR-018, milestones 5a-5f below) and resolution errors are exact (87/87); all broken files match the Java server except b0055 (ResolveVisitor's abstract-interface instantiation, a resolution check not ported) |
| 6 | documentSymbol, workspace symbol | 2 | done 2026-12-17: rust/workspace mirrors the server's state (ADR-019) and answers both methods; 44/44 recorded answers match offline (rust/workspace/tests/sessions.rs) and through the front door: 72/72 replay, fallback rate 92% (518 of 562 messages; was 100%). Six new sessions `Manual.symbols.*` (kinds, script, broken_order, disk, range_edit, config) |
| 7 | definition, typeDefinition | 4 | done 2026-12-17: rust/workspace/src/nav.rs ports DefinitionProvider, TypeDefinitionProvider, getNodeAtLineAndColumn (TimSort's binary insertion sort, ClassNode equality by name) and GroovyASTUtils (getDefinition, getTypeOfNode, overload scoring, getMethods/getField up the superclass chain into class-path classes) over the node index (ADR-020). 4000 of 4008 recorded answers match offline; 8 left to Java on purpose (a parameter default value's type). Front door: 77/77 replay; Java answers 513 of 4557 client messages (11%), 475 of 562 on the sessions before this unit (was 518). Five new sessions `Manual.definition.*` (members, cross_file, script, shapes, every_position: both methods at every position of three files). A deliberately wrong port (backing field URI) fails replay |
| 8 | hover | 4 | done 2026-12-17: nav.rs ports HoverProvider, GroovyNodeToStringUtils and GroovydocUtils (Java's regexes with ASCII classes) on unit 7's lookup, which now keeps what hover prints of class-path members and classes (primitives and JVM-named arrays as Class-backed nodes). Hover at every position surfaced a resolver gap, fixed in rust/resolve/src/statics.rs (ADR-021): 99/99 oracle cases. 3772/3772 recorded hovers and 4008/4008 definitions match offline, none left to Java (literal parameter defaults are now typed). Front door: 79/79 replay; Java answers 488 of 8312 client messages (6%), 442 of 562 on the sessions before unit 7. New sessions `Manual.hover.every_position` (five files) and `Manual.hover.cross_file`. A deliberately wrong port fails replay |
| 9 | references, rename | 4 | done 2026-12-17: nav.rs ports ReferenceProvider, RenameProvider and getReferences with Java's object identity (ADR-022): lazy proxies equal nothing, imports crash references (left to Java, whose error passes through), this()/super() are their own constructors, older files point at older nodes; rename's substring, name patterns and skipped kinds as Java has them. Navigation fixes on the way: array and primitive receivers, Groovy's shared empty argument list, implicit `it` and catch parameters, generated parameters; the AST marks this()/super() (special calls, exact for StaticImportVisitor now). 4617 of 4711 recorded answers match offline; 64 left to Java on purpose (stale constructor lookup), 30 are Java errors. Front door: 83/83 replay; Java answers 598 of 13039 client messages (5%), 427 of 562 on the sessions before unit 7. New sessions `Manual.references.every_position`, `Manual.references.cross_file`, `Manual.rename.every_word`, `Manual.rename.crlf`. Oracle: 101/101. A deliberately wrong port fails replay |
| 10 | signatureHelp | 4 | done 2026-12-17: nav.rs ports SignatureHelpProvider; the mirror replays the placeholder edits of completion and signature help (ADR-023). 2777/2777 recorded signature helps match offline; all units' answers match (fallbacks: trailing-dot and reparsed-unseen files, listed in tests/sessions.rs). Front door: 88/88 replay; Java answers 1180 of 17311 client messages, 421 of 562 on the sessions before unit 7. A deliberately wrong port fails replay |
| 11 | completion | 3, 4 | done 2026-12-17: nav.rs ports CompletionProvider (members of the left side's type, scopes, types with the class index and its 1000-name cap, imports) on facts the resolver now dumps (ADR-024). 367 of 430 recorded completions match offline; 63 left to Java on purpose (trailing dots, files parsed again unseen). Every answer of every ported method matches. Front door: 90/90 replay; Java answers 1122 of 17620 client messages (6%), 392 of 562 on the sessions before unit 7: what remains is the server's own work (initialize, document sync and diagnostics, shutdown) and methods it does not implement. New sessions `Manual.completion.words` (word ends), `Manual.completion.empty_prefix`. Oracle: 106 cases, one PENDING (ADR-023). A deliberately wrong port fails replay |
| 12 | Lift: remove the Java fallback; update vscode-extension and sublime-text | all | done 2026-12-17 (registry settled by ADR-027 to ADR-030; the lift proved by replay, ADR-031): the server runs without Java (rust/app/src/server.rs): initialize, shutdown, publishDiagnostics from the mirror's compiles (only sources Groovy processes again, with empty lists for cleared files), Java's errors for unimplemented and unknown methods (ADR-025). On the way: trailing-dot command calls lowered as Groovy reads them (only `x.` + `new`/`class`/`this`/`super` stays marked, PENDING), compiled-only class nodes Java links, named-argument calls decided before reading classes. Every recorded answer matches with nothing left to Java; replay 90/90 of the Rust binary alone (also `cargo test` in rust/app). vscode-extension starts the Rust binary with JAVA_HOME; sublime-text and README updated |

## Open questions

- **Error data of unimplemented methods.** Methods lsp4j declares but this server does not
  implement (e.g. `textDocument/formatting`) answer -32603 with a Java stack trace in
  `error.data`. The front door passes it through, so replay matches today; once a Rust unit must
  answer them, the user decides whether `data` is part of the contract (needs an ADR).
- **Unrecordable bug.** The endless loop in `Positions.getOffset` (ADR-011) is reached by a
  completion or ranged didChange past the end of the text; it cannot be recorded (Java hangs),
  so the Rust behavior there gets a Rust test instead.

## Unit 5: syntax errors from Groovy's grammar (ADR-018)

Milestones, each held to an oracle (crate `rust/grammar`):

| # | Milestone | Oracle | State |
| ---: | --- | --- | --- |
| 5a | Grammar data: Groovy 4.0.26's serialized ATNs and vocabulary | extracted from the jar | done 2026-12-16: rust/grammar/data/grammar.json.gz (oracle/extract.sh), grammar sources in rust/grammar/grammar/ |
| 5b | ATN deserializer | the fork's deserialized ATN (states, rules, transitions) | done 2026-12-16: rust/grammar (groovyls-grammar) src/deserialize.rs, optimizer passes included; tests/atn.rs matches oracle/atn.json.gz (oracle/atn.sh, AtnStructure.java) state for state, lexer 1864 and parser 1885 states |
| 5c | Lexer with Groovy's lexer predicates, actions and modes | token streams of corpus and broken files | done 2026-12-16: rust/grammar src/lexer.rs (fork Lexer + LexerATNSimulator without the DFA cache, GroovyLexer members, rollback) and src/chars.rs (Java 21 Character classes, data/chars.json.gz); tests/lexer.rs matches oracle/tokens.json.gz (oracle/tokens.sh, TokenDump.java) on 763 files (corpus, broken, grammar/lexcases): tokens, listener errors and the stopping exception |
| 5d | LL parser simulator with Groovy's predicates | accept/reject on corpus and broken files | done 2026-12-16: rust/grammar src/parser.rs (the generated GroovyParser's walk: LL(1) tests vs adaptivePredict, + loops, left-recursive contexts, Groovy's predicates, t arguments/locals/returns, switch-expression counter, bail error strategy, SLL then LL as AstBuilder.buildCST), src/predict.rs (fork ParserATNSimulator, SLL DFA cache), src/pcontext.rs, src/pconfig.rs, src/semantic.rs, src/ll1.rs, src/tokens.rs; tests/parser.rs matches oracle/parse.json.gz (oracle/parse.sh, ParseTrace.java) on 780 files: every adaptivePredict call and result, how each phase ends, listener errors, tokens read, parse tree; tests/ll1.rs matches the 120 adaptivePredict decisions in the bytecode (oracle/adaptive.sh). Groovy's results do not depend on its DFA cache (fresh vs shared runs identical) |
| 5e | Error strategy: position, message, count | `rust/syntax/broken/diagnostics.jsonl` | done 2026-12-17: rust/grammar src/errors.rs (AstBuilder.buildCST's collected SyntaxExceptions: every listener error, a lexer GroovySyntaxError as fatal; LanguageServerErrorCollector never stops early); tests/diagnostics.rs matches the parse errors of 644 of 648 broken files, the 4 others are pending (3 AstBuilder checks, 5f; 1 ResolveVisitor error). groovyls-syntax now takes the verdict and errors from Groovy's grammar and lowers accepted files with tree-sitter (one broken file, b0055, has no AST: Groovy accepts it, tree-sitter does not); groovyls-resolve publishes every syntax error: diag-parse 18/18 |
| 5f | AstBuilder's semantic syntax errors | broken files | done 2026-12-17: rust/grammar src/ast_checks.rs (+ ast_checks/decl.rs, ast_checks/exprs.rs) walks the parse tree in AstBuilder's order; errors it throws stop the walk and leave no AST, errors it only collects (`super` casts, record instance fields, compact constructors) keep the AST and the compile goes on (groovyls-syntax returns both, groovyls-resolve publishes them before resolution errors). Every reachable check is ported: command expressions, assignments, assert, try and resources, break/continue/return, class headers, ModifierManager, methods (incl. interface parameter defaults), parameters, split properties, records and compact constructors, arguments, lists, spread, array dimensions, void, primitive calls, number literals (deferred), switch statements and expressions. tests/ast_checks.rs matches oracle/astcases.jsonl (oracle/astcases.sh) on 153 cases in grammar/astcases/; rust/resolve/tests/astcases.rs checks the same cases through the whole compile (AstBuilder and resolution errors). Not ported, unreachable from Groovy's grammar: the `Unsupported ...` errors, `Method body is required` (t=1 never occurs), `` `yield` is expected`` (a branch always has a statement), `Import statement not expected here` and `The statement(...) not expected here`, `Unexpected arguments`/`Unsupported arguments`, `void[] is an invalid type`, TryWithResourcesASTTransformation's check. Approximation: `Expression.getText()` in messages (interface parameter defaults, this()/super() calls) covers literals, variables and calls by name, else the source text |

### Background

- **Syntax-error diagnostics.** Groovy reports a syntax error where its ANTLR parser's
  prediction fails (`Unexpected input: '<text from the decision start>'`), one character wide,
  and in the server about half of them twice (`LanguageServerErrorCollector` lets the source be
  parsed again). On 648 generated broken files (`rust/syntax/oracle/broken.py`, Groovy's
  diagnostics in `rust/syntax/broken/diagnostics.jsonl`), tree-sitter's first error is on
  Groovy's line for 54%, at its exact position for 31%, and the two disagree on whether there is
  an error at all for 10 files. Matching exactly needs Groovy's own grammar and error strategy.

## Open questions from unit 3

- Overload order of core JDK types (ADR-016) and Groovy's own classes (ADR-015): done in
  rust/classpath (`src/bundled.rs`); every class fact now matches the oracle.
- **Open-file order (unit 4 and the services).** The Java server keeps open documents in a
  `HashMap<URI, String>` (`FileContentsTracker`), so it adds them to the compilation unit in
  Java's hash order over the URIs, which decides error order and which files go unparsed after a
  syntax error. The Rust server must reproduce `java.net.URI.hashCode` and `HashMap` iteration.
- **Incremental compilation (services).** Later requests reuse the compilation unit and replace
  only changed sources (`CompilationUnitFactory.create`); unit 4's oracle compiles each case
  fresh, so this behavior is held to the recorded sessions only.
- **Java crashes on some code.** Groovy 4.0.26 throws `GroovyBugError` in CANONICALIZATION
  whenever a class implements a trait or an interface with a default method (minimal cases:
  `trait N {}; class C implements N {}`, `interface S { default String d() { "s" } }; class C
  implements S {}`); the server logs it and keeps the half-transformed AST. Decided by ADR-017:
  the Rust server resolves it correctly and the difference is intended.- **cafebabe 0.9.0** rejects one valid JDK 25 class (a dynamic constant as a bootstrap argument);
  `read_class` retries around it. Worth reporting upstream; note under ADR-013 if kept.

## Facts checked

- Groovy columns (unit 2): a node starts at a code-point column and ends at its last token's start
  plus that token's UTF-16 length, so after an emoji the next token's start is one column short in
  UTF-16 terms. This is the off-by-one ADR-011 keeps. The parser research's claim that Groovy
  counts code points throughout was only half right.

- The Java server, built with Gradle 9.1 on Temurin 21 (ADR-014), passes all 51 JUnit tests, and
  the shadow jar answers `initialize` and `shutdown` over stdio (`shutdown` returns `{}`).
- On JDK 21 the 66 sessions replay 66/66 against Java twice and through the front door; Java's
  stderr shows no compile crashes in the idioms, multi-file and syntax-error sessions.
- Java limits the recordings show (to port as they are, ADR-005): renaming a class or a method
  used in other files returns no edits; signatureHelp in a script body returns no signatures;
  typeDefinition of a script variable or JDK type returns nothing; `def msg = "${..}"` hovers as
  `GString msg` and `def s = 'a' + /b/` as `Object s`.

## Recorded sessions

- `rust/recorder/capture.sh` turns the JUnit tests into client sessions
  (`rust/app-cases/lsp/sessions/GroovyServices*.client.jsonl`); src/ is not changed.
- `rust/recorder/sessions.py` writes the hand-made sessions (`Manual.*`): idiomatic Groovy
  (closures, GStrings, default parameters, scripts), hover, references, rename, document and
  workspace symbols, definition, type definition, hover, references and rename (at every word,
  and at every position of several files, CRLF too), several files, didChange/didClose, syntax and unresolved-class errors, emoji
  and CRLF positions, positions outside the document, files on disk, a classpath jar via
  didChangeConfiguration, unknown methods. A `<name>.files/` folder next to a session is copied
  into the workspace; `{rootpath}` is the workspace as a plain path.
- `rust/lsp-replay` records a server's answers (`*.server.jsonl`) and replays another server
  against them, normalized per ADR-003:

  ```sh
  cargo build --release --manifest-path rust/lsp-replay/Cargo.toml
  JAVA_HOME=/usr/lib/jvm/temurin-21-jdk ./gradlew build
  rust/target/release/lsp-replay record rust/app-cases/lsp/sessions -- /usr/lib/jvm/temurin-21-jdk/bin/java -jar "$PWD/build/libs/groovy-language-server-all.jar"
  ```

  `replay` instead of `record` compares; add `--case <name>` to rerun one session. The JDK the
  sessions were recorded on is in `rust/app-cases/lsp/JDK.txt` (ADR-008).

## The server

- `rust/app` (binary `groovy-language-server`) is the server: an LSP server on stdio, written by
  hand (ADR-002). `src/server.rs` gives every client message to the state mirror
  (`rust/workspace`), sends the diagnostics each compile publishes, and answers every request:
  `initialize`, `shutdown`, the providers (units 6 to 11), and Java's errors for what the Java
  server did not implement (ADR-025). There is no Java fallback any more (unit 12).
- It reads JDK classes from `JAVA_HOME`, or `java` on `PATH`.
- Replay it (also `cargo test` in rust/app, `tests/replay.rs`):

  ```sh
  cargo build --release --manifest-path rust/app/Cargo.toml
  JAVA_HOME=/usr/lib/jvm/temurin-21-jdk \
  rust/target/release/lsp-replay replay rust/app-cases/lsp/sessions -- "$PWD/rust/target/release/groovy-language-server"
  ```

## Out of scope

- New LSP features before cutover (ADR-005).
- The `deployMoonshine*` Gradle tasks: they copy the jar into a Moonshine-IDE checkout; Moonshine's
  switch to the binary is the user's step at cutover.
