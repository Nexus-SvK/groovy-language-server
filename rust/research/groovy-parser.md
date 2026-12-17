# Research: parsing Groovy 4 in the Rust server

Question: what should the Rust server use to parse Groovy 4 source into a syntax tree with precise
positions and good error recovery? Researched 2026-12-16. Every claim cites a primary source;
repo facts (stars, dates, commit counts) come from the GitHub REST API and the crates.io API on
that date.

## 0. What the Java server actually needs from a parser

The server compiles to `Phases.CANONICALIZATION` and ignores `CompilationFailedException`
([GroovyServices.java](../../src/main/java/net/prominic/groovyls/GroovyServices.java), `compile()`),
then walks the *Groovy AST* (not a concrete syntax tree) with
[ASTNodeVisitor.java](../../src/main/java/net/prominic/groovyls/compiler/ast/ASTNodeVisitor.java).
The visitor records every non-synthetic node with a parent link and finds "the node at a
position" by range containment (`getNodeAtLineAndColumn`, innermost start wins). Nodes it indexes:

- Declarations: `ModuleNode`, `ClassNode` (plus its unresolved superclass and interfaces when
  they have a line), `ImportNode` (regular, star, static, static-star), `ConstructorNode`,
  `MethodNode`, `Parameter`, `FieldNode`, `PropertyNode`.
- Statements: block, `for`, `while`, `do/while`, `if/else`, expression, `return`, `assert`,
  `try/catch/finally`, `catch`, empty, `switch`, `case`, `break`, `continue`, `synchronized`,
  `throw`.
- Expressions: method call, static method call, constructor call, binary (declarations arrive
  here: `visitDeclarationExpression` is commented out), ternary, Elvis, postfix, prefix, boolean,
  not, closure, tuple, list, array, map, map entry, range, spread, spread-map, method pointer
  (`.&`), unary minus/plus, bitwise negation, cast, constant, class expression, variable,
  property, attribute (`.@`), field, GString, closure list, bytecode.

Consequence: the Rust parser must feed a lowering step that produces this node set with
Groovy-compatible ranges (start line/col and last line/col for every node).

The test suite (51 `@Test`s across 5 files in [src/test/java](../../src/test/java/net/prominic/groovyls))
exercises only Java-shaped Groovy: classes, constructors, typed fields and locals, methods with
typed parameters, `this.x`, `new T()`, static calls, `import`, arrays, and completion after a
dangling `.` (e.g. `GroovyServicesCompletionTests`, `GroovyServicesDefinitionTests`). No test
uses closures, GStrings, command chains, traits or slashy strings, so tests alone will not catch
parser regressions on idiomatic Groovy; a corpus is needed (section 4).

Error handling today: the Groovy 4 parser *bails on the first syntax error* and yields no AST.
`DescriptiveErrorStrategy extends BailErrorStrategy` and throws `ParseCancellationException` from
`recover`/`recoverInline`
([DescriptiveErrorStrategy.java@4.0.26](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/internal/DescriptiveErrorStrategy.java)),
and `buildCST` converts that into `CompilationFailedException`
([AstBuilder.java@4.0.26](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java),
lines ~198-260). That is why `GroovyServices.completion` inserts a placeholder `a` (or `a()` after
`new X`) at the cursor and recompiles before completing
([GroovyServices.java](../../src/main/java/net/prominic/groovyls/GroovyServices.java), lines ~231-255).
A recovering parser can remove that hack, but behaviour must stay equivalent (ADR-003 in
[DECISIONS.md](../DECISIONS.md)).

## 1. Existing tree-sitter Groovy grammars

| Grammar | License | Activity | crates.io | Notes |
|---|---|---|---|---|
| [dekobon/tree-sitter-groovy](https://github.com/dekobon/tree-sitter-groovy) | Apache-2.0 OR MIT ([Cargo.toml](https://github.com/dekobon/tree-sitter-groovy/blob/main/Cargo.toml)) | last push 2026-12-16, ~570 commits, 469 by the owner | [`dekobon-tree-sitter-groovy` 0.8.0](https://crates.io/crates/dekobon-tree-sitter-groovy) (2026-12-13, ~229k downloads) | standalone, 5.1k-line `grammar.js` + 7.9k-line C external scanner |
| [murtaza64/tree-sitter-groovy](https://github.com/murtaza64/tree-sitter-groovy) | MIT | last push 2026-09-27, 16 open issues | not published (its Cargo name `tree-sitter-groovy` 0.0.1 is taken) | 806-line grammar, no external scanner; vendored by [arborium](https://github.com/bearcove/arborium/blob/main/langs/group-bark/groovy/def/arborium.yaml) |
| [amaanq/tree-sitter-groovy](https://github.com/amaanq/tree-sitter-groovy) | MIT (Cargo.toml) | last push 2024-11-19 | [`tree-sitter-groovy` 0.1.2](https://crates.io/crates/tree-sitter-groovy) (2024-11-19, needs tree-sitter 0.24) | `grammar(Java, …)` extension, 399 lines |
| [Decodetalkers/tree-sitter-groovy](https://github.com/Decodetalkers/tree-sitter-groovy) | MIT | last commit 2026-11-08 | not published | 171 lines, Gradle-DSL subset ("treesitter for groovy dsl") |

There is no Groovy grammar in the `tree-sitter-grammars` org (`GET /repos/tree-sitter-grammars/tree-sitter-groovy` returns 404).
Forks of dekobon also exist on crates.io (`tree-sitter-groovy-sqry`,
[groovyfmt's vendored copy](https://github.com/costajohnt/groovyfmt/blob/main/grammar/README.md)).

### Construct coverage

Sources: each repo's `grammar.js`, test corpus and README, read at HEAD on 2026-12-16.

- **dekobon**: README "Operator coverage" lists `?.`, `??.`, `*.`, `.&`, `.@`, `::`, `?[]`,
  `*`/`*:` spread, `?:` and `?=`, ranges `..`/`..<`/`<..`/`<..<`, `=~`/`==~`, `===`, `<=>`,
  `!in`/`!instanceof`, `as` — each a distinct named node
  ([README](https://github.com/dekobon/tree-sitter-groovy/blob/main/README.md#operator-coverage)).
  Covers GString `${}` and `$a.b` (§5.7), slashy and dollar-slashy (§5.4, §6.2), closures with
  `->` params and `it` (§5.8), command chains `juxt_function_call` (§5.5), lambdas (§5.16),
  method refs (§5.14), `def` positions (§5.12), annotations (§5.9), generics, multi-assignment
  `def (a, b) = …` and `(a, b) = …`, traits/records/sealed (§6.7, §6.13), switch arrows and
  `yield` ([SPECIFICATION.md](https://github.com/dekobon/tree-sitter-groovy/blob/main/SPECIFICATION.md)).
  Test corpus has a file per construct
  ([test/corpus](https://github.com/dekobon/tree-sitter-groovy/tree/main/test/corpus)).
  It targets **Groovy 6** and accepts a superset of Groovy 4 (e.g. `==>`, `??.`, rest bindings)
  ([SPECIFICATION.md §1.2](https://github.com/dekobon/tree-sitter-groovy/blob/main/SPECIFICATION.md#12-non-goals)).
  Documented gaps: newline is mostly whitespace, so `a\n+ b` joins into one statement; `{` after
  `new T(...)` is always an anonymous class body; typed-local-vs-call heuristics differ from Groovy
  in some cases
  ([README Known limitations](https://github.com/dekobon/tree-sitter-groovy/blob/main/README.md#known-limitations),
  [docs/divergences-from-spec.md](https://github.com/dekobon/tree-sitter-groovy/blob/main/docs/divergences-from-spec.md)).
- **murtaza64**: GStrings (`${}`, and `$a.b` lexed as one `identifier` token, so no structure
  inside), triple-quoted, slashy, dollar-slashy, closures, `juxt_function_call`, `def`,
  annotations, generics, `?.`, `*.`, `.&`, `.@`, Elvis
  ([grammar.js](https://github.com/murtaza64/tree-sitter-groovy/blob/main/grammar.js), `access_op`,
  `_interpolate_string`, `interpolation`). Missing (no rule in grammar.js): traits, records,
  lambdas, `::`, switch expressions. Open issues: "Multiple assignment causes error",
  "try-statement doesn't support multiple catches", "Enum and new case syntax support",
  "Problems with juxt_function_call"
  ([issues](https://github.com/murtaza64/tree-sitter-groovy/issues)). Slashy vs division is left
  to tree-sitter's context-aware lexing (no external scanner).
- **amaanq**: inherits Java's grammar, so lambdas, records, `::`, generics and annotations come
  from Java; no slashy or dollar-slashy strings in its `grammar.js`; command chains take only
  literal/identifier/map arguments (`_juxt_argument_list`)
  ([grammar.js](https://github.com/amaanq/tree-sitter-groovy/blob/master/grammar.js)). dekobon's
  README says it mis-shapes Elvis, `?.`, spread, regex operators, traits and identity operators as
  Java-shaped trees ([README](https://github.com/dekobon/tree-sitter-groovy/blob/main/README.md)).
- **Decodetalkers**: no interpolation, closures, annotations or Groovy operators in its
  [grammar.js](https://github.com/Decodetalkers/tree-sitter-groovy/blob/master/grammar.js).

### Error handling and positions in tree-sitter

Tree-sitter always returns a tree; unparseable spans become `ERROR` nodes and inserted tokens
become `MISSING` nodes (`Node::is_error`, `is_missing`, `has_error` in
[docs.rs tree_sitter::Node](https://docs.rs/tree-sitter/latest/tree_sitter/struct.Node.html)).
Recovery is generic, not grammar-tuned: dekobon's 0.8.0 changelog records an `ERROR` that "ran on
past the next declarations and methods" before a fix
([CHANGELOG](https://github.com/dekobon/tree-sitter-groovy/blob/main/CHANGELOG.md)); dekobon adds
explicit error productions in places (e.g. `def (a, b)` with no `=` keeps later statements as
statements, [SPECIFICATION.md §4](https://github.com/dekobon/tree-sitter-groovy/blob/main/SPECIFICATION.md#4-statement-and-declaration-coverage)).
Incremental reparse with external-scanner state is tested
([incremental_reparse.rs](https://github.com/dekobon/tree-sitter-groovy/blob/main/bindings/rust/tests/incremental_reparse.rs)).
Positions: rows and columns are zero-based and `column` "represents the number of bytes between
the position and beginning of the line"
([tree-sitter docs, basic parsing](https://github.com/tree-sitter/tree-sitter/blob/master/docs/src/using-parsers/2-basic-parsing.md);
[docs.rs Point](https://docs.rs/tree-sitter/latest/tree_sitter/struct.Point.html), tree-sitter 0.27.3).
So byte columns must be converted for both Groovy-compatible and LSP positions.

## 2. Other options

**Rust Groovy parsers on crates.io** (search `q=groovy`, 2026-12-16):
[`groovy`/`groovyrs`](https://github.com/MenkeTechnologies/groovyrs) is a lexer/parser/compiler
to a VM ("Groovy as a fusevm frontend"), 2 stars, not built for editors;
[`oak-groovy`](https://crates.io/crates/oak-groovy) 0.0.11, 453 downloads, last update 2026-03-30.
Neither documents error recovery or LSP-grade positions. No other hand-written Groovy parser
crate exists.

**Generate from the ANTLR grammar with antlr4rust.** The original
[rrevenantt/antlr4rust](https://github.com/rrevenantt/antlr4rust) stopped at `antlr-rust`
0.3.0-beta (last commit 2022-10). A continuation lives in the
[antlr4rust/antlr4](https://github.com/antlr4rust/antlr4) fork (branch `rust-target`) with crate
[`antlr4rust`](https://crates.io/crates/antlr4rust) 0.6.0 (2026-09-27, BSD-3-Clause); its README
says "it remains unclear how to best make this widely available" and that actions use `recog`
instead of `this`
([runtime/Rust/README.md](https://github.com/antlr4rust/antlr4/blob/rust-target/runtime/Rust/README.md)).
Groovy's grammar is not target-neutral: both grammars set `superClass = AbstractLexer/AbstractParser`
and carry Java `@members` blocks
([GroovyLexer.g4](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/antlr/GroovyLexer.g4),
[GroovyParser.g4](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/antlr/GroovyParser.g4));
the lexer keeps a paren stack, a last-token check for regex, and seven lexer modes; the parser
calls Java `SemanticPredicates` (`isInvalidMethodDeclaration`, `isInvalidLocalVariableDeclaration`,
`isFollowingArgumentsOrClosure`)
([SemanticPredicates.java](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/SemanticPredicates.java)).
All of that must be rewritten in Rust, and Groovy itself runs on a forked runtime
(`me.sunlan:antlr4-runtime` 4.13.2.6,
[build.gradle](https://github.com/apache/groovy/blob/GROOVY_4_0_26/build.gradle),
[versions.properties](https://github.com/apache/groovy/blob/GROOVY_4_0_26/versions.properties))
and retries in LL mode after SLL fails (AstBuilder `buildCST`). ANTLR's default recovery would
replace Groovy's bail strategy, so error trees would not match Groovy anyway, and `AstBuilder`
(4,880 lines) would still need porting to get the AST.

**Hand-written recursive descent.** Size target: `GroovyParser.g4` is 1,304 lines with 164 parser
rules; `GroovyLexer.g4` is 999 lines with 230 lexer rules (incl. fragments) — counted from the
4.0.26 sources above. The expression grammar is one precedence-climbing rule, so a Pratt parser
covers most of it. A lossless green/red tree ([rowan](https://github.com/rust-analyzer/rowan)) with
resilient-LL recovery as described in
[matklad's tutorial](https://matklad.github.io/2023/05/21/resilient-ll-parsing-tutorial.html)
gives grammar-tuned recovery (e.g. a dangling `foo.` becomes a property access with a missing
name — exactly the completion case). Cost: the whole Groovy surface, including command chains
and GString lexing, must be reimplemented and tested by us.

## 3. Traps

1. **Newline sensitivity.** `NL` is a real token; it is hidden only inside `(`, `[`, `?[` —
   the lexer comment says "the new lines between "{" and "}" can not be ignored"
   ([GroovyLexer.g4](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/antlr/GroovyLexer.g4),
   `isInsideParens`, `NL : LineTerminator { ignoreTokenInsideParens(); }`); statements end at
   `sep : (NL | SEMI)+` and rules sprinkle `nls`
   ([GroovyParser.g4](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/antlr/GroovyParser.g4)).
   `try (` is not treated as a paren. A `\` before a line break is whitespace (`WS`, `LineEscape`).
   dekobon instead puts newlines in `extras` and says inside `{` "a newline is likewise just
   whitespace, matching Groovy's rule"
   ([SPECIFICATION.md §5.10](https://github.com/dekobon/tree-sitter-groovy/blob/main/SPECIFICATION.md#510-statement-terminators))
   — which contradicts the Groovy lexer above; its README lists the resulting misreadings.
2. **Closure vs block.** `closure : LBRACE (nls (formalParameterList nls)? ARROW)? sep? blockStatementsOpt RBRACE`
   and `block : LBRACE sep? blockStatementsOpt RBRACE`; `statement` tries `block` first
   ([GroovyParser.g4](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/antlr/GroovyParser.g4)),
   so `{` at statement start is a block, while after an expression on the same line it is a
   trailing closure argument (`commandExpression`, `isFollowingArgumentsOrClosure`). Also
   `new T() {` anonymous class vs closure call (dekobon limitation above).
3. **Command chains.** `a b c d` means `a(b).c(d)`; odd element counts end in a property access
   ([core-domain-specific-languages.adoc, "Command chains"](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/spec/doc/core-domain-specific-languages.adoc)).
   Typed declaration `Foo bar` vs call `foo bar` depends on the predicate
   `isInvalidLocalVariableDeclaration` (capitalisation-based).
4. **GString nesting.** The lexer pushes `DQ_GSTRING_MODE`/`TDQ_`/`SLASHY_`/`DOLLAR_SLASHY_` modes
   then `GSTRING_TYPE_SELECTOR_MODE`; `${` re-enters `DEFAULT_MODE` (so nested strings and
   closures inside `${}` lex normally) and `$ident` enters `GSTRING_PATH_MODE`
   ([GroovyLexer.g4](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/antlr/GroovyLexer.g4)).
   Only dotted paths `$a.b.c` are allowed without braces, no calls
   ([core-syntax.adoc, String interpolation](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/spec/doc/core-syntax.adoc)).
   In slashy/dollar-slashy strings `$` starts interpolation only before a Java letter
   (`isFollowedByJavaLetterInGString`); `$$` and `$/` are escapes in dollar-slashy.
5. **`/` slashy vs division.** A slashy string may start only if the previous token is *not* in
   `REGEX_CHECK_ARRAY` (`++`, `--`, `this`, `}`, `]`, `)`, GString end, literals, identifiers)
   and the next char is not `*` ([GroovyLexer.g4](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/antlr/GroovyLexer.g4)).
   `//` is always a comment, so an empty slashy string is impossible, and slashy strings are
   multiline ([core-syntax.adoc, Slashy string](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/spec/doc/core-syntax.adoc)).
   dekobon's scanner uses a different, explicit allow-list
   ([SPECIFICATION.md §5.4](https://github.com/dekobon/tree-sitter-groovy/blob/main/SPECIFICATION.md#54-slashy-strings-vs-division)).
6. **Positions.** Groovy sets `columnNumber = token.getCharPositionInLine() + 1` and
   `lastColumnNumber = charPositionInLine + 1 + text.length()` (exclusive end)
   ([PositionConfigureUtils.java](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/util/PositionConfigureUtils.java),
   lines 46-78). Lines are 1-based. The char stream comes from `CharStreams.fromReader`
   ([AstBuilder.java](https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java),
   `createCharStream`), which in ANTLR builds a `CodePointCharStream`, and the lexer increments
   `charPositionInLine` by 1 per input symbol, resetting only on `'\n'`
   ([CharStreams.java](https://github.com/antlr/antlr4/blob/4.13.2/runtime/Java/src/org/antlr/v4/runtime/CharStreams.java),
   [LexerATNSimulator.consume](https://github.com/antlr/antlr4/blob/4.13.2/runtime/Java/src/org/antlr/v4/runtime/atn/LexerATNSimulator.java)).
   So Groovy columns count **Unicode code points, a tab is 1, and `\r` counts as a column**
   (upstream ANTLR code; Groovy's fork `me.sunlan:antlr4-runtime` should be confirmed with a probe
   file). The Java server converts by subtracting 1 from line and column
   ([GroovyLanguageServerUtils.createGroovyPosition](../../src/main/java/net/prominic/groovyls/util/GroovyLanguageServerUtils.java))
   and sends that as the LSP character, whose default meaning is UTF-16 code units
   ([LSP 3.17, Position / PositionEncodingKind](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#positionEncodingKind)).
   Code points equal UTF-16 units only in the BMP, so the Java server is off by one per astral
   character (emoji) before the column. tree-sitter gives UTF-8 bytes. The Rust server needs a
   per-file line index mapping byte ↔ code point ↔ UTF-16, and must decide (ADR-003) whether to
   reproduce the Java off-by-one or fix it. Note also that `node.getText().length()` for the end
   column is UTF-16 length in Java.
7. **Groovy 4 vs later grammars.** dekobon follows Groovy 6 where versions differ (§1.2 of its
   spec), so it accepts code Groovy 4.0.26 rejects; syntax diagnostics will not match Groovy's
   messages (the Java server publishes Groovy's `SyntaxException` text).

## 4. Recommendation

**Use `dekobon-tree-sitter-groovy` as the concrete parser, pinned to an exact version (or
vendored generated `parser.c`/`scanner.c` at a known commit, as
[groovyfmt does](https://github.com/costajohnt/groovyfmt/blob/main/grammar/README.md)), and write
a Rust lowering pass from its CST to a Groovy-AST-shaped tree covering exactly the node set in
section 0, with Groovy-compatible (1-based, code-point) start/end positions computed from byte
offsets through a line index, converted to UTF-16 at the LSP boundary.**

Why:
- Only grammar that covers every construct in the brief (GStrings, both slashy forms, closures,
  command chains, traits, lambdas, `::`, `def`, annotations, generics, multi-assignment, `?.`,
  `*.`, Elvis, records, switch expressions); actively maintained; dual-licensed; on crates.io
  with a Rust binding and incremental-reparse tests.
- Always yields a tree with `ERROR`/`MISSING` nodes, which removes the need for the
  placeholder-insertion hack and gives partial ASTs on broken files, where Groovy gives none.
- Incremental reparse is cheap on every keystroke.

Trade-offs and mitigations:
- **Bus factor / churn**: one main author (469 of ~570 commits), node kinds renumber between
  releases (0.8.0 changelog). Pin; keep the lowering pass the only code that knows node kinds.
- **Divergences from Groovy** (newline handling, `new T() {`, declaration heuristics, Groovy 6
  superset). Mitigate with a conformance corpus: run Groovy 4.0.26's `AstBuilder` and the Rust
  parser+lowering over the same files (test fixtures, Gradle/Jenkins samples, the grammar's
  `test/corpus` inputs) and diff node kinds and ranges. Report divergences upstream.
- **Generic recovery**: an `ERROR` can swallow large regions. Keep a targeted fallback for
  completion (e.g. treat `expr.` + `ERROR` as a property access with an empty name) in the
  lowering pass.
- **7.9k-line C scanner**: C code in the build (cc crate), fuzz it with the corpus.
- **Diagnostics**: syntax error messages will differ from Groovy's; decide under ADR-003 whether
  that is in the equivalence bar.

Rejected: murtaza64/amaanq/Decodetalkers (coverage gaps listed in section 1); antlr4rust
(Java-embedded actions and predicates to rewrite, fork runtime of unclear future, bail-vs-recover
semantics differ anyway, and `AstBuilder` must still be ported). Keep a **hand-written resilient
recursive-descent parser** (rowan + Pratt, sized at ~164 parser rules) as the escape hatch if the
conformance diff shows divergences the lowering pass cannot absorb; the lowered AST interface
should be parser-agnostic so it can be swapped in without touching the providers.
