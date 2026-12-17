# Decisions for the Rust rework

Architecture decisions for porting groovy-language-server to a pure Rust app. Numbered in order and
never renumbered; a changed decision gets a new ADR that supersedes the old one.

## ADR-001: Write a Groovy front end in Rust instead of porting the Java units
Status: accepted (2026-12-16)
Context: Every provider reads the AST the Groovy compiler produces when
`GroovyServices.compile()` runs it to `Phases.CANONICALIZATION` (parse, AST conversion, semantic
analysis with type resolution against the JDK and classpath). The Java code in this repo is a
thin layer (~3.5k lines) over that compiler; no Rust crate offers Groovy semantic analysis
(`tree-sitter-groovy` is syntax only). Porting the Java units one by one over a JNI bridge would
keep the JVM and gain nothing.
Decision: Build a Rust Groovy front end: a parser, an AST, name and type resolution, and a reader
for JDK and jar class files. A Rust LSP front door owns stdio from the start and forwards each LSP
method to the original Java server until that method is answered in Rust; the fallback is removed
at the lift.
Consequences: The analyzer's unit plan (9 Java units, JNI bridges) is not followed unit by unit;
units in MAP.md are LSP features and front-end layers. Behavior is proved at the LSP boundary
(ADR-002), not per Java function. The Groovy compiler's resolution rules must be reimplemented to
the extent the 9 features observe them.

## ADR-002: Prove behavior with recorded LSP sessions
Status: accepted (2026-12-16)
Context: The app is a JSON-RPC language server over stdio, not a CLI; the analyzer's "cli"
shape is wrong. The repo has JUnit tests for completion, definition, signature help and type
definition (~1.6k lines) that describe requests and expected results.
Decision: Cases are LSP sessions (initialize, didOpen/didChange, feature requests, shutdown)
recorded against the Java server and replayed against the Rust build. Sources: the existing JUnit
tests, sample Groovy projects, and trap inputs (non-ASCII identifiers, CRLF, UTF-16 positions,
syntax errors, unresolved types).
Consequences: Recording needs a session driver that frames messages with `Content-Length`;
plain stdin/stdout trycmd cases are not enough on their own.

## ADR-003: Equivalence bar
Status: accepted (2026-12-16)
Context: Several result lists are built from `HashMap`/`HashSet` in Java, so their order is not
stable or reproducible. Diagnostic messages are the Groovy compiler's own text.
Decision: Results must carry the same data. Lists of completion items, document and workspace
symbols, references, rename edits and published diagnostics compare in any order. Everything else
matches exactly. Diagnostics must match in range and severity; message text may differ.
Consequences: The replay normalizer sorts those lists before comparing; the port itself must still
produce every element.

## ADR-004: Keep configuration and transport
Status: accepted (2026-12-16)
Context: Editors (Moonshine IDE, the VS Code extension, Sublime Text) send `groovy.java.home` and
`groovy.classpath` through `workspace/didChangeConfiguration`, and talk over stdio.
Decision: Keep both settings with the same names, types and meaning, and stdio as the default
transport.
Consequences: `groovy.java.home` selects the JDK whose classes the Rust front end reads;
`groovy.classpath` lists jars (and folders) to read class files from.

## ADR-005: Feature scope is frozen until cutover
Status: accepted (2026-12-16)
Context: The server supports completion, definition, documentSymbol, hover, references, rename,
signatureHelp, workspace symbol and typeDefinition, plus published diagnostics.
Decision: Port these at their current behavior; add no features before the cutover.
Consequences: Known bugs are ported as they are and fixed afterwards with the user's yes.

## ADR-006: Targets and packaging
Status: accepted (2026-12-16)
Context: Today the server ships as `groovy-language-server-all.jar` run with `java -jar`.
Decision: One static binary per platform: Linux, macOS and Windows. Update `vscode-extension` and
the `sublime-text` instructions to start the binary instead of `java -jar`.
Consequences: Reading JDK classes still needs a JDK on disk (via `groovy.java.home` or
`JAVA_HOME`), but no JVM process runs.

## ADR-007: Checkpoints and cutover
Status: accepted (2026-12-16)
Context: The port spans many sessions.
Decision: Stop for the user's go-ahead after each LSP feature moves to Rust. Run the Rust server
beside the Java server until every recorded session replays at 100%, then switch.
Consequences: The Java server stays in the repo as the reference and the fallback until the lift.

## ADR-008: Find the JDK and read its classes in Rust
Status: accepted (2026-12-16)
Context: The Java server never reads `groovy.java.home`; only `vscode-extension` uses it to pick
the JVM that runs the server, so the Java server resolves `java.*` types against its own JVM
(research/class-files.md). A Rust binary has no JVM.
Decision: Look for the JDK in this order: the `groovy.java.home` setting, `JAVA_HOME`, then `java`
on `PATH`. Read JDK 9+ classes from `lib/modules` with our own jimage reader (existing crates reject
format 1.1 and attribute kind 8 from JDK 27), and JDK 8 classes from `rt.jar`. With no JDK found,
keep running and leave `java.*` types unresolved.
Consequences: Adds to ADR-004: `groovy.java.home` now also selects the JDK the server reads.
Recorded sessions pin the JDK the Java server ran on, and replay must use the same one.

## ADR-009: Parse with tree-sitter and lower to a Groovy-shaped AST
Status: accepted (2026-12-16)
Context: research/groovy-parser.md. `dekobon-tree-sitter-groovy` is the only grammar that covers
Groovy 4 syntax broadly (traits, records, lambdas, slashy strings, command chains). It targets
Groovy 6, treats newlines differently from Groovy, and its error messages differ.
Decision: Use `dekobon-tree-sitter-groovy` at a pinned version (vendor the generated parser if
needed), plus a lowering pass to the node set `ASTNodeVisitor` indexes, with Groovy's ranges.
Hold it to a conformance corpus whose node kinds and ranges come from Groovy 4.0.26. If it fails
that corpus badly, replace it with a hand-written recursive-descent parser.
Consequences: The corpus must include idiomatic Groovy (closures, GStrings, command chains),
which the 51 JUnit tests do not.

## ADR-010: Files with syntax errors behave as in Java until cutover
Status: accepted (2026-12-16)
Context: Groovy 4.0.26 stops at the first syntax error: the broken file gets no AST, files parsed
after it are not parsed, and no file is resolved (research/groovy-resolution.md).
Decision: Reproduce this until cutover. Answering from tree-sitter's partial tree is the first
improvement after cutover.
Consequences: The parser must report the first syntax error at Groovy's position, and the
compile order of files must match Java's.

## ADR-011: Known bugs
Status: accepted (2026-12-16)
Context: The Java server has bugs that recorded sessions will show: the property list for
dot-completion is always empty (`GroovyASTUtils.java:251`), columns are off by one per
astral-plane character (emoji) before the position, parameter names are `arg0`/`param0`, and
`Positions.getOffset` loops forever when the position's line is past the end of the text.
Decision: Port all of them as they are, except the endless loop: the Rust returns "not found"
(-1) there, listed as an intended difference.
Consequences: Fixing any of the others is a separate change after cutover, with the user's yes.

## ADR-012: LSP stack
Status: accepted (2026-12-16)
Context: research/lsp-stack.md. lsp4j 0.12 handles one message at a time on one thread; some
results cannot be expressed with `lsp-types` (`-1` in signature help, `version` left out of
rename, `{}` from shutdown).
Decision: `lsp-server` for the message loop, `lsp-types` for request params, own serde types for
results where `lsp-types` differs from lsp4j. One message at a time, in order.
Consequences: No async runtime. `$/cancelRequest` has no effect, as in Java.

## ADR-013: Class files
Status: accepted (2026-12-16)
Context: research/class-files.md.
Decision: `cafebabe` to read `.class` files, our own parser for generic signatures, the `zip`
crate for jars, and multi-release jar lookup keyed to the selected JDK's version.
Consequences: Reads only what the providers use (names, modifiers, supertypes, fields, method
signatures, MethodParameters).

## ADR-014: Recordings are made on JDK 21
Status: accepted (2026-12-16)
Context: The Java server bundles Groovy 4.0.26, whose ASM cannot read class files of major
version 69 (JDK 25). On JDK 25, semantic analysis aborts ("BUG! exception in phase 'semantic
analysis' ... Unsupported class file major version 69") whenever a source makes the compiler load
a JDK class, so most results come back empty. Fedora 45 ships only JDK 25; Temurin 21 is installed
from Adoptium's repository at `/usr/lib/jvm/temurin-21-jdk`.
Decision: The reference Java server is built and run on Temurin 21.0.13.1 (see
`rust/app-cases/lsp/JDK.txt`), for recording, for replaying it, and as the front door's fallback.
The JDK 25 recordings are discarded.
Consequences: Equivalence (ADR-003) holds against the Java server on JDK 21. The Rust server reads
JDK 25+ classes (ADR-008), where the Java server fails; that difference is outside the recorded
contract, and the Rust behavior there is tested in Rust.

## ADR-015: Groovy's own classes come from a generated table
Status: accepted (2026-12-16)
Context: Resolution needs Groovy's classes (default imports `groovy.lang.*` and `groovy.util.*`,
and any explicitly imported Groovy class). The Java server reads them from its bundled Groovy
4.0.26 jar, about a dozen of them (`Closure`, `GString`, `Range`, `Script`, the `Tuple` classes)
through reflection, whose member order HotSpot decides and no class file records
(rust/classpath/DIFFERENCES.md).
Decision: The unit 3 class oracle dumps, on Temurin 21, the facts the providers read for every
public class of the Groovy 4.0.26 jar (the shaded `groovyjarjar*` packages left out). The Rust
binary embeds that table, compressed.
Consequences: Exact facts and order for Groovy's classes. Changing the Groovy version means
regenerating the table with the oracle (frozen until cutover by ADR-005). The binary ships
Groovy's NOTICE.

## ADR-016: Member order of reflection-backed JDK types comes from a recorded table
Status: accepted (2026-12-16)
Context: The Java server builds the 19 core JDK types (`String`, `Object`, `List`, ...) through
reflection, so their methods and constructors come in HotSpot's order, not the class file's.
Signature help lists overloads in that order.
Decision: Ship a table of that order for those types, recorded with the class oracle on Temurin
21 (ADR-014); the class-file reader supplies every other fact.
Consequences: Signature help matches the recordings. On another JDK the order may differ from
what Java would show there; the recordings define the contract.

## ADR-017: Do not reproduce Groovy's crash on trait and default-method implementations
Status: accepted (2026-12-16)
Context: In the Java server, Groovy 4.0.26 throws `GroovyBugError` in CANONICALIZATION
("ClassNode#getTypeClass for X called before the type class is set") whenever a class implements
a trait or an interface with a default method (minimal case: `trait N {}; class C implements N
{}`). `GroovyServices.compile()` logs it and keeps the half-transformed AST, so the features work
on whatever state the compiler stopped in. Reproducing that means modelling where Groovy stops
part way through a phase.
Decision: The Rust server resolves such code as Groovy would without the crash. Every difference
this causes is an intended difference.
Consequences: Sessions and oracle cases whose Java run crashed are not held to the Java output:
the resolution oracle marks them (`crash` in `oracle.json`), the comparison and `cargo test` skip
them by name with this ADR as the reason, and a recorded session that hits it needs an entry in
its known differences. Behavior there is checked with Rust tests instead.

## ADR-018: Syntax errors come from a port of Groovy's own grammar
Status: accepted (2026-12-16)
Context: The Java server publishes Groovy's syntax errors: its ANTLR parser parses in SLL mode,
then again in LL mode with error listeners, and stops at the first error (`DescriptiveErrorStrategy`,
a `BailErrorStrategy`). The error is placed at the offending token, one character wide; a
`NoViableAlt` from prediction is reported twice (`reportError` and `recover`), an input mismatch
from `match` once. On 648 generated broken files, tree-sitter's first error is at Groovy's
position for 31% and disagrees on whether there is an error at all for 10 (which decides the
whole compile, ADR-010). Groovy 4.0.26 uses the "optimized" ANTLR fork (serialized ATN
version 3), with 21 lexer and 6 parser predicates and lexer modes for GStrings and slashy strings.
Decision: Port Groovy's grammar as the judge of syntax: an ANTLR ATN interpreter in Rust (ATN
deserializer, lexer simulator, LL parser simulator with the fork's prediction, Groovy's error
strategy) running Groovy 4.0.26's own serialized lexer and parser ATNs (extracted from the jar
like the class tables, ADR-015), with Groovy's predicates and lexer actions ported by hand.
tree-sitter keeps building the tree for files the grammar accepts.
Consequences: Whether a file has a syntax error, where, the message and the count follow Java.
Each layer is held to its own oracle (ATN structure, token stream, first error) on the corpus and
the broken files. Errors `AstBuilder` raises while building the AST (e.g. "Method definition not
expected here") are a separate port on top. Several sessions of work; tree-sitter's positions
stay in use until the port matches.

## ADR-019: Ported units answer through a mirror of the server's state; Java still sees every message
Status: accepted (2026-12-17)
Context: The Java server's answers depend on state built from every client message: the open
documents, one compilation unit kept for the session (a changed source is removed and added again
at the end), and an AST node index per file that is only refreshed for the file a message is about
(other files keep the nodes of the compile that last visited them). Requests also change that
state: most of them recompile when their document is not the last one compiled, and the compile
publishes diagnostics. Answering a request in Rust alone would drop those notifications and leave
Java's state, and every later answer, different from the recordings.
Decision: `rust/workspace` (groovyls-workspace) mirrors the server's state from the client
messages alone and compiles with groovyls-resolve. The front door gives every client message to
the mirror and still forwards it to Java. For a method a ported unit claims, the mirror's answer
replaces Java's response to that request id when it arrives, so Java's notifications keep their
place; where the mirror knows Java throws, it answers `None` and Java's response passes through.
Rust-answered requests are not written to the fallback journal. `RUST_ANYTHING_UNIT_<NAME>=original`
turns a unit off. When diagnostics and every request are answered in Rust, the lift stops
forwarding and removes the child.
Consequences: The fallback rate counts requests answered by Rust, while Java keeps running until
the lift. Each unit's answers are also checked offline: `rust/workspace/tests/sessions.rs` feeds
the recorded client messages to the mirror and compares with the recorded answers. Known gap:
completion and signatureHelp apply a placeholder edit and recompile when no node is at the
position (`getNodeAtLineAndColumn`, ported with units 10 and 11); the mirror treats them as a
plain context change until then.

## ADR-020: Navigation answers only from files Java linked, and from facts held to the sessions
Status: accepted (2026-12-17)
Context: `getDefinition` and `getTypeOfNode` follow object identity. A member found through a type
is the node the requesting file was resolved against, and its URI comes from the visitor's lookup
table, keyed by identity. Java keeps unchanged modules when a source is compiled again, so a file
can point at nodes of an older compile of another file, and nodes the visitor did not index (a
property's synthetic backing field, closure and loop parameters, generated synthetic members)
have no URI, so the request's URI is used. The mirror compiles everything again and holds the
nodes per file as visited (ADR-019). Navigation also reads facts the resolution oracle does not
check: where a variable is declared, whether a field is declared with `def`, initial values, and
which index entries are the same node visited twice.
Decision: `rust/workspace/src/nav.rs` ports the lookup over the node index. It answers only when
every file it read was visited from its current compile and none was compiled after the
requesting file; otherwise, and for lookups that could find a member the index does not hold
(synthetic dispatchers and missing-member handlers, enum bridge constructors) or that need a
parameter default value's type, it leaves the answer to Java. The extra facts come from
`groovyls-resolve` (`accessedSpan`, `accessedClass`, `accessedHasDefault`, `dynamic`, `initial`,
`hasDefault`, `dup`). They are not in the oracle; the recorded sessions check them, including
`Manual.definition.every_position` (definition and type definition at every position of three
files).
Consequences: Java quirks come through as recorded: an inherited property of a class in another
file resolves to its backing field, so the answer has the superclass's range and the requesting
file's URI. Classes outside the workspace come from the class reader (unit 3); a name the
resolver did not find is a member-less class whose superclass is Object, as Groovy's
`ClassHelper.make` builds it. Hover, references and rename (units 8 and 9) reuse the same lookup.

## ADR-021: Resolver gaps that navigation finds are fixed in the resolver, against the oracle
Status: accepted (2026-12-17)
Context: Hover at every position showed Java answering `null` on calls the mirror resolved. The
resolver (unit 4) had not ported StaticImportVisitor's rewrite of implicit-`this` calls into
`StaticMethodCallExpression` (to a static import, or a static method of the class or a
superclass that no instance method takes), so the node shapes differed from Java's. Definition
(unit 7) read the same wrong shapes, though no recording had reached them. The oracle corpus is
built from the recorded sessions, so new sessions also give new resolver cases.
Decision: A difference navigation reveals in the AST is fixed in `groovyls-resolve` and checked
by regenerating the corpus (`oracle/corpus.py`) and the oracle (`oracle/build.sh`), not worked
around in navigation. `rust/resolve/src/statics.rs` ports the rewrite. The forms that rewrite to
other shapes (a static field or property called as a closure, accessor imports, a call in the
arguments of `this(...)`/`super(...)` where that decides, calls in traits) are marked
`unmodelled`, and navigation leaves any file holding one to Java. The oracle now runs in
`rust/target/` (since the cargo workspace; first `rust/resolve/target/`) rather than tmpfs, which lists folders newest first, so disk files come in
the order the corpus's file system gives, as `Files.walk` sees them.
Consequences: 99/99 corpus cases match the oracle, incl. the new sessions. Not ported yet, and not
reached by any session: StaticImportVisitor's rewrite of a variable bound to a static import into
a property expression (research/groovy-resolution.md 2.5, first point).

## ADR-022: References follow Java's object identity, Groovy's equals quirks included
Status: accepted (2026-12-17)
Context: `getReferences` keeps every indexed node, in every file, whose definition `equals` the
offset node's. Recorded sessions and Java probes (rust probes run with the server's own classes)
showed the identity rules that decide this:
- a decompiled class-path class's private members are `LazyMethodNode`/`LazyFieldNode`/
  `LazyConstructorNode` proxies whose `equals` delegates to the wrapped node, so they equal
  nothing, not even themselves: references to them are empty;
- `ImportNode.hashCode()` returns 0 the first time it is called, so the visitor's lookup table
  never finds an import again: its URI and parent are null, references that include one throw
  in `astNodeToLocation`, and rename skips it;
- `this(...)` and `super(...)` call constructors of `ClassNode.THIS`/`SUPER`, class nodes of
  their own, not Object's;
- a file compiled before another file points at that file's older nodes, which equal nothing
  current; class nodes compare by name and still match.
Decision: `nav.rs` gives every definition an identity key that reproduces these rules (class
nodes by name, workspace nodes by index, reflected class-path members by class and position,
lazy proxies none, implicit `it` by its closure, catch parameters by their catch block). The
resolver marks `this(...)`/`super(...)` in the AST. References that would include an import are
left to Java, which answers with its error. A node found through a file compiled after the
node's own, whose answer could differ in the older version, is left to Java too.
Consequences: rename reproduces Java's edits (open documents only; fields, parameters and
constructors never renamed; the class-name pattern's `dollarIndex != 01` bug), in Java's HashMap
order of URI strings. `lsp-replay` compares references and a rename's document changes in any
order (ADR-003), because that order comes from a hash of the recording machine's paths.

## ADR-023: The mirror replays the placeholder edits; files whose AST may differ go to Java
Status: accepted (2026-12-17)
Context: With no node at the position, completion and signature help edit the document through
`didChange` (`a`, `a()` after `new X`, or `)`), compile, answer, and put the text back with a
second compile; an edit that throws changes nothing and is not undone. Two shapes of the mirror's
AST can differ from Java's: a member access whose dot ends a line (tree-sitter reads
`b.` + `def c = a.next` as a declaration, Groovy as `b.def(c = a.next)`), and a kept source the
visitor indexed with no AST that Groovy parses again unseen.
Decision: `Services::with_placeholder` replays both edits for completion and signature help
(closing ADR-019's known gap). The syntax crate marks a trailing-dot module (`trailing_dot`);
navigation and symbols leave such files to Java. A lookup that reaches a class of a file parsed
again unseen is left to Java.
Consequences: Signature help (unit 10) is answered in Rust. The trailing-dot lowering gap stays in
`rust/resolve/tests/conformance.rs` PENDING until the lowering reads Groovy's command calls.

## ADR-024: Completion follows Groovy's member lists and Java's name quirks
Status: accepted (2026-12-17)
Context: `CompletionProvider` reads more of the AST than the other providers: a class's whole
`getFields()` and `getMethods()` (backing fields of properties and Groovy's generated members
included), declared variables per scope, a supertype reference's `getUnresolvedName()`, the
created type's position in `new X(...)`, the package node, and the ClassGraph scan of the class
path (`rust/classpath/src/index.rs`, ADR-013).
Decision: The resolver dumps these as navigation facts (not in the oracle): `fields` and `methods`
of every class (static flags as Groovy sets them, EnumVisitor's members by name), a supertype
reference's `unresolvedName` (as written, except that ResolveVisitor renames a class of the same
file found under the module's package; a nested class found through `$` is unknown, `null`, and
left to Java), `typeSpan` of constructor calls, and the module's `package` and `packageSpan`.
`nav.rs` ports the provider with Java's quirks: properties never listed for a member access,
`detail` of a class in the default package is `""` and still gets an import edit, the module's
package keeps Groovy's trailing dot so the same-package check never matches, an import has no
enclosing module (ADR-022). The workspace class list comes in a HashMap order the mirror does
not model: when names repeat, or the 1000-name cap could be reached inside it, Java answers.
Consequences: completion answers are compared as sets (ADR-003). Completion of an empty or very
short prefix returns up to 1000 class items: the recorded sessions sample such positions rather
than taking every position.

## ADR-025: The Rust server answers alone; errors compare by code and message
Status: accepted (2026-12-17; the error rule by the user)
Context: With units 6 to 11 answered in Rust, Java still sent `initialize`, `shutdown`, the
diagnostics of every compile, and its errors: the internal error lsp4j returns for a method the
server does not implement (`textDocument/formatting`), "Unsupported request method" for unknown
ones, and the NullPointerException of references that include an import (ADR-022). Its error
replies carry a JVM stack trace as `data`.
Decision: `rust/app` runs without the Java server (unit 12). It answers `initialize` with the Java
server's fixed capabilities and `shutdown` with `{}`, ends on `exit`, sends the diagnostics of
each compile of the mirror, and replies with Java's error codes and messages, without a `data`
stack trace. Replay compares an error by its code and message only (an amendment to ADR-003;
the user chose it over sending recorded trace text). Diagnostics follow Groovy's phases: a
compile reports the errors of the sources it processes (fresh ones, and those a fatal syntax
error stopped), a source that went through every phase is not processed again, and files that
had diagnostics get an empty list when they have none (`prevDiagnosticsByFile`).
Consequences: Where the mirror has no answer (`nav::Unanswered`: a lookup that could reach a member
Groovy generates as synthetic, more than 31 nodes at a position, nested catch parameters, a
default value that is not a literal, `x.` with `new` on the next line), the server replies with an
internal error where Java answered; no recorded session reaches one. The Java server stays in
the repository as the reference (`src/`, `build.gradle`) and for recording new sessions.

## ADR-026: Typed node facts after the dump
Status: accepted (2026-12-17)
Context: Navigation read the resolver's facts through string keys of the dump's JSON
(`n.facts["originType"].as_str()`), about 50 lookups where a misspelled key fails silently.
Decision: The workspace reads each node's dump into `visitor::Facts` once, when the visitor
indexes a compile: typed fields named after the dump's keys, `Initial` for a field's initial
value, and `Member` lists for a source class's fields and methods. Navigation, completion and
symbols read only these fields. The resolver keeps producing the dump's JSON: it is the shape
the oracle conformance tests compare, so the JSON stays the one boundary between the crates.
Consequences: A new fact needs a field in `Facts` and a line in `Facts::from_dump`. Behavior is
unchanged: absent and null facts are `None` or `false` as the lookups read them before.

## ADR-027: Waive 1 obligation
Status: accepted (2026-12-17)
Context: no recorded case exercises 1 obligation: `export:src/main/java/net/prominic/groovyls/GroovyLanguageServer.java#main`
Decision: waived, because main is the whole server: the 90 recorded LSP sessions in rust/app-cases/lsp/sessions run it, and the Rust server replays them 90/90 (rust/app/tests/replay.rs); the registry cannot bind LSP session cases
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-028: Waive 10 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 10 obligations: `export:rust/classpath/oracle/ClassOracle.java#main`, `export:rust/classpath/oracle/fixture/src/fixture/Generic.java#multi`, `export:rust/classpath/oracle/fixture/src/fixture/Named.java#add`, `export:rust/grammar/oracle/AtnDump.java#main`, `export:rust/grammar/oracle/AtnStructure.java#main`, `export:rust/grammar/oracle/CharTables.java#main`, `export:rust/grammar/oracle/ParseTrace.java#main`, `export:rust/grammar/oracle/TokenDump.java#main`, `export:rust/resolve/oracle/ResolveDump.java#main`, `export:rust/syntax/oracle/AstDump.java#main`
Decision: waived, because test oracle tools and fixtures written for the port under rust/*/oracle/ to produce ground truth for the conformance tests; not part of the Groovy Language Server
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-029: Waive 31 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 31 obligations: `export:src/main/java/net/prominic/groovyls/compiler/util/GroovyASTUtils.java#findAddImportRange`, `export:src/main/java/net/prominic/groovyls/compiler/util/GroovyASTUtils.java#getDefinition`, `export:src/main/java/net/prominic/groovyls/compiler/util/GroovyASTUtils.java#getEnclosingNodeOfType`, `export:src/main/java/net/prominic/groovyls/compiler/util/GroovyASTUtils.java#getFieldFromExpression`, `export:src/main/java/net/prominic/groovyls/compiler/util/GroovyASTUtils.java#getFieldsForLeftSideOfPropertyExpression`, `export:src/main/java/net/prominic/groovyls/compiler/util/GroovyASTUtils.java#getMethodFromCallExpression`, `export:src/main/java/net/prominic/groovyls/compiler/util/GroovyASTUtils.java#getMethodOverloadsFromCallExpression`, `export:src/main/java/net/prominic/groovyls/compiler/util/GroovyASTUtils.java#getMethodsForLeftSideOfPropertyExpression`, `export:src/main/java/net/prominic/groovyls/compiler/util/GroovyASTUtils.java#getPropertiesForLeftSideOfPropertyExpression`, `export:src/main/java/net/prominic/groovyls/compiler/util/GroovyASTUtils.java#getPropertyFromExpression` and 21 more, listed in rust/obligations-decisions.toml
Decision: waived, because internal static helpers of the Java server, not a public API: callers reach them only through LSP requests, which the 90 recorded sessions in rust/app-cases/lsp/sessions exercise and the Rust server replays 90/90 (rust/app/tests/replay.rs)
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-030: Attest 6 families: export, command, flag, route, env, error-path
Status: accepted (2026-12-17)
Context: the ledger cannot prove these families complete (`export`: partial, 42 listed, 2 not listed; `command`: unknown, 0 listed, 2 not listed; `flag`: unknown, 0 listed, 2 not listed; `route`: unknown, 0 listed, 2 not listed; `env`: unknown, 0 listed, 2 not listed; `error-path`: unknown, 0 listed, 2 not listed)
Decision: attested by a person, because the server's interface is LSP over stdio, covered by the 90 recorded sessions in rust/app-cases/lsp/sessions that the Rust server replays 90/90; main reads no arguments; src/main/java reads no environment variables or system properties; there are no HTTP routes; the sessions cover the error replies, compared by code and message (ADR-025)
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-031: The lift is proved by session replay, not by `app lift`
Status: accepted (2026-12-17; by the user)
Context: `rust-anything app lift` reads `rust/app/rust-anything.json`, which only `app front-door`
writes, and knows only the front doors that command generates (a clap CLI, an axum HTTP server, a
library crate). This server speaks LSP over stdio; its front door was written by hand from the
start (ADR-001) and proved by recorded sessions (ADR-002), so the file never existed and `app
lift` stops before any check. Generating a front door now would scaffold a CLI or HTTP app in
rust/app, where the real server lives.
Decision: The lift counts as done on the evidence of each check `app lift` would make: the
fallback is gone (unit 12, `rust/app/src/server.rs` never starts Java); the pure binary replays
all 90 recorded sessions (`rust/app/tests/replay.rs`, run by `cargo test --workspace`);
`rust-anything obligations . --check` lists nothing (ADR-027 to ADR-030). The gate of each unit
does not apply: the units are LSP features proved by session replay, with no rust-anything unit
crates.
Consequences: `app lift` is not run on this repository and the port is done without it. The
replay test is the check that stands in for it, in CI and after every change; a new session that
the Rust server does not match is a bug in the port.
