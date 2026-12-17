# groovyls-syntax

Unit 2 of the Rust rework (rust/MAP.md): parses Groovy with tree-sitter
(`dekobon-tree-sitter-groovy`, ADR-009) and lowers the tree to the AST that Groovy 4.0.26 builds by
the end of CONVERSION, with Groovy's node kinds and positions. `index` ports the Java server's
`ASTNodeVisitor`: the nodes it records, their order and their parents.

## Proof: the parser oracle

- `oracle/AstDump.java` parses a file with the real Groovy 4.0.26 compiler (from
  `build/libs/groovy-language-server-all.jar`) to CONVERSION, runs the server's own
  `ASTNodeVisitor`, and prints every indexed node: kind, Groovy's raw positions, parent, name.
- `oracle/build.sh` dumps every `corpus/*.groovy` to `corpus/*.oracle.json` on Temurin 21
  (ADR-014).
- `cargo run --bin syntax-dump -- <files>` prints the same JSON from the Rust side.
- `oracle/compare.py [--show N] [prefix]` compares the whole corpus; `oracle/diff.py <stem>` diffs
  one file. `cargo test` runs the same comparison (`tests/conformance.rs`).

Status: all 80 corpus files match the oracle exactly (2,386 of 2,386 nodes), and the error
verdict (Groovy builds an AST or not) matches on all of them. Not covered yet: the position and
message of the first syntax error (tree-sitter's differ from Groovy's; unit 5), and Groovy code
beyond the corpus. Add a file to `corpus/`, run `oracle/build.sh`, and `cargo test` holds the
parser to it.

## Corpus

- `s_*`: every distinct document text from the recorded LSP sessions
  (`oracle/corpus_from_sessions.py`).
- `h_*`: hand-written idiomatic Groovy (statements, expressions, closures, command chains,
  declarations, scripts, Unicode, CRLF).
- `e_*`: files with syntax errors (Groovy builds no AST for them, ADR-010).

## Groovy rules found with the oracle

- A node's start column counts code points; its last column is its last token's start plus the
  token's length in UTF-16 units (`pos.rs`). A plain string literal is one token.
- Inside a path (`a.b`, `a[i]`, `f(x)`, trailing closures) each node spans only its own element
  (`.b`, `[i]`, `(x)`, `{ }`); the outermost node spans the whole path.
- Parentheses widen the inner expression's span.
- A constructor call's argument list has no position; a tuple of named arguments keeps its own.
- GString string constants span the lexer's tokens, each up to and including the next `$`.
- A closure's block spans its statements, not the braces.
- Method parameter default values are not visited.
- A property's initial value is indexed twice, the second time under its synthetic backing field.
- With exactly one class in the file, imports have no parent; with more, the last class.
- tree-sitter reads `public abc() {}` as a constructor; it is a method unless named like the class.
- Groovy desugars at CONVERSION, and the index shows the result: switch expressions become a
  closure call over `__$$sevN`; try-with-resources becomes generated `__$$primaryExcN` code;
  multi-catch gives one catch per type, each with its own copy of the block; `finally` is wrapped
  in a block starting at the keyword; `this(...)`/`super(...)` are constructor calls; an Elvis
  node is visited twice, its condition and value being one node.
- `EmptyStatement.INSTANCE` and `MethodCallExpression.NO_ARGUMENTS` are single shared nodes.
- Classes are added to the module when they start (inner and anonymous `Outer$N` classes after
  their outer class), except an enum's constant classes, which come before the enum. A member
  class starts at its `class` keyword; a top-level class at its modifiers and annotations.
- `EnumVisitor` runs at CONVERSION: constants become fields without initial value, `MIN_VALUE`
  and `MAX_VALUE` are indexed fields without position, and the synthetic `values`, `next`,
  `previous`, `valueOf`, `$INIT` and `<clinit>` methods have indexed code (`ordinal` is one node
  used three times).
- Annotation member values are visited before the imports; a record's compact constructor is
  one of them, as a closure. An annotation type's member default is the member's code.

## Grammar gaps worked around

- Enum constants with a body (`BLUE { ... }`) are not in the grammar (its author documents them
  as unsupported). `src/enum.rs` blanks those bodies out, parses the rest, and parses each body
  alone as a class body at its original line and column.
- `take 2 of "apples"` parses as two commands; they are joined into `take(2).of("apples")`.
- `import java.util.` followed by a line parses as one import; it is reported as an error, as
  Groovy does.
