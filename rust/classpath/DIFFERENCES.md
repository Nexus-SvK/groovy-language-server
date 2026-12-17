# Differences between the Rust reader and the Java oracle

Run on Temurin 21.0.13.1 (`oracle/compare.sh`, 2026-12-16). Everything not listed here matches
exactly: 1151 + 44 classes identical, every fact of the 14691 to 14704 class index entries, the
package lists and the boot-layer module map.

## 1. Member order of reflection-backed classes

**Status:** for the 19 core JDK types this is closed by ADR-016: `src/bundled.rs` puts their
members in the order recorded on Temurin 21 (`data/core-order.json.gz`, keyed by return type,
name and parameter types, since bridge methods share the rest). What remains: 50 classes (2 in
`classes.txt`, 48 in `classes-wide.txt`) of application-loader JDK modules (`jdk.jshell`,
`com.sun.source`, ...) keep class-file order; their facts match.

**What (before ADR-016):** 78 classes (13 in `classes.txt`, 65 in `classes-wide.txt`) had the
same fields, methods and constructors with the same facts, but `getMethods()` /
`getDeclaredConstructors()` listed them in a different order. Fields always match in order.

**Which classes:** only reflection-backed nodes (`"node": "ClassNode"`): the 19 core JDK types of
`ClassHelper` (`Object`, `String`, `Integer`, `List`, `Map`, `Iterator`, `Class`, `BigDecimal`,
`Pattern`, ...) and classes of application-loader JDK modules (`jdk.compiler`, `jdk.jshell`, ...).
Every decompiled class (1097 of them) matches in order.

**Cause:** Groovy builds these nodes from `Class.getDeclaredMethods()` /
`getDeclaredConstructors()` of the server's own JVM. HotSpot returns methods in the order of its
internal method array, sorted by the address of the name symbol (`Method::sort_methods`), which
depends on the JVM build and its CDS archive, not on the class file. The Rust reader gives class
file order.

**Where it shows:** signature help lists overloads in `getMethods(name)` order (e.g. the
`String.indexOf` overloads); overload choice in `GroovyASTUtils.getMethodFromCallExpression`
works on that list. Completion is not affected (names only, compared in any order, ADR-003).
The order table covers the core types (ADR-016).

## 2. Groovy's own classes (resolved, ADR-015)

Closed. In the Java server only the Groovy classes `ClassHelper` builds in resolve, because the
compiler's GroovyClassLoader sits on the JDK platform loader: `groovy.lang.Closure`, `GString`,
`GroovyObjectSupport`, `MetaClass`, `Range`, `Reference`, `Script`,
`org.codehaus.groovy.runtime.GeneratedClosure` and `GeneratedLambda` (9 of the jar's 1,849
named classes; `oracle/groovy-classes.txt` lists all that were tried). Their facts are embedded
from the oracle (`data/groovy-classes.json.gz`, `src/bundled.rs`). Every other Groovy class,
`groovy.transform.CompileStatic` included, is unresolved in Java too.

## 3. Known limits, not observed in the oracle

- A `jimage` resource compressed with `compact-cp` (only images made with
  `jlink --compress=1`) is reported as an error; `zip` compression is read. Neither Temurin 21
  nor Fedora's JDK 25 compresses resources.
- A decompiled class whose member types cannot be resolved (a jar missing from the class path)
  makes Groovy throw while initialising the node; the Rust reader names such types anyway.
- A DecompiledClassNode whose `getTypeClass()` was called by other compiler code gets JVM
  array names (`[Lpkg.X;`) from then on; the Rust reader only gives those to core types,
  primitives and application-module classes (what the oracle shows).
- The reflection field filter (`Reflection.fieldFilterMap`, hides `Class.classLoader` and
  `Class.classData`) is hard-coded for JDK 21.
