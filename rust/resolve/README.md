# Unit 4: name and type resolution

Goal: from the parser's AST (rust/syntax) and the class reader (rust/classpath), compute what the
Groovy 4.0.26 compiler leaves on the AST at the end of CANONICALIZATION, as far as the Java
server's providers read it (research/groovy-resolution.md section 3.2).

## Proof: the resolution oracle

- `oracle/ResolveDump.java` builds a workspace with the Java server's own
  `CompilationUnitFactory` and `FileContentsTracker`, compiles it to CANONICALIZATION as
  `GroovyServices.compile()` does, indexes it with the server's `ASTNodeVisitor`, and prints, per
  source unit in compilation order, every indexed node with its resolution facts:
  expression types, variables' origin type, dynamic flag and the variable they access, class
  nodes' resolved name, supertypes and modifiers, method return types, modifiers and declared
  variables, field and parameter types, import types, Groovydoc text; plus every error the
  compiler collected, and a crash if Groovy threw one.
- `oracle/corpus.py` builds `corpus/<case>/`: one case per recorded session (the documents open
  before its first request, its files on disk, and the classpath jar case), and one per
  hand-written parser corpus file. `oracle/build.sh` writes `corpus/<case>/oracle.json` on
  Temurin 21 (ADR-014).

## The Rust resolver

- `src/java.rs`: Java's `String.hashCode`, `Path.toUri` encoding, `URI.hashCode` and `HashMap`
  iteration order; `compile_order` adds disk files, then open documents in the order the Java
  server's `HashMap<URI, String>` gives.
- `src/lib.rs`: `compile` follows Groovy's phases: a syntax error stops CONVERSION, files before
  it keep an unresolved AST, it and later files get none.
- `src/types.rs`: class lookup in ResolveVisitor's order (own and nested classes, same file,
  imports and aliases, same package, star imports, compile unit, default imports, class path
  only from a file without a package); an import that does not resolve still names the type.
- `src/facts.rs`: one walk per module in VariableScopeVisitor's order. It binds uses to locals,
  parameters, catch and loop variables, then fields (properties through their backing field), not
  in script classes; resolves every type; rewrites what Groovy rewrites (class names used as
  values and `a.b.C` chains become class expressions, `c(x)` on a local becomes `c.call(x)`,
  supertype and constructor names take the resolved name, empty argument lists become tuples);
  and records the facts and the "unable to resolve class" errors.
- `case.rs` + `src/bin/resolve-dump.rs`: a corpus case compiled from the Rust side;
  `oracle/compare.py` compares it key by key; `cargo test` runs `tests/conformance.rs`.

- `src/generate.rs`: the members Groovy generates after resolution, ported from Groovy 4.0.26's
  `InnerClassVisitor`, `InnerClassCompletionVisitor`, `EnumCompletionVisitor` and
  `TupleConstructorASTTransformation.addSpecialMapConstructors`: `this$0`, constructors of
  anonymous classes (with holders for captured locals), `this` passed to inner-class
  constructors, the `this$dist$*` dispatchers, `$p$` constructors and the six missing-member
  handlers of inner classes, and the implicit, `__str`/`__int` and bridge constructors of enums.
  This code is `late`: the facts pass applies no rewrites to it, and its variables carry their
  type and target as Groovy builds them.

Status (2026-12-16): all 87 compared cases match the oracle exactly (5,791 nodes, every fact,
every "unable to resolve" error). One case is excluded by ADR-017 (Groovy crashes on a class
implementing a trait or an interface with a default method).

Found with the oracle and not in the research:

- A use of a local variable takes its declared type boxed (`int` → `Integer`), a use of a field
  or parameter the declared type as is.
- Method `syntheticPublic` is true only when the method has some modifier, `def` or annotation
  but no visibility; a constructor without visibility always.
- Only 9 Groovy classes resolve in the Java server (ADR-015).
- Groovy shares several nodes the index shows: `VariableExpression.THIS_EXPRESSION`,
  `ArgumentListExpression.EMPTY_ARGUMENTS`, `ConstantExpression.NULL`, the target of a
  dispatcher, an enum constructor's parameters reused by its constant classes.
- Enums: final unless a constant has a body; a constant's class has modifiers `ENUM|FINAL` and
  extends the enum; an enum constructor without visibility is private. Methods of an enum
  constant's body are synthetic-public with no modifier; methods of an anonymous class are not.
- A spread in user code is typed `Object[]`, in generated code `Object`.
- Annotation types are `INTERFACE|ABSTRACT|ANNOTATION`, implement
  `java.lang.annotation.Annotation`, and their members are abstract; a trait is not an interface
  yet at CANONICALIZATION; a record is not final but its components are; a record's
  `@RecordType` does not resolve in the Java server.
- A non-static inner class sees its outer class's fields; a generic placeholder stands for its
  bound's erasure (or `Object`).
