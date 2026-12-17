# Reading JDK and jar classes from Rust

Research for the Rust front end (ADR-001, ADR-004 in `rust/DECISIONS.md`). Repo paths are relative to
the repo root; `GS` = `src/main/java/net/prominic/groovyls`. Lines marked **[local]** were checked
on this machine (Fedora OpenJDK 25 at `/usr/lib/jvm/java-25`) with `javap`, `jimage`, `unzip`. Every
other claim has a URL. Crate facts are from the published `.crate` sources on crates.io (Dec 2026).

## 1. What the Java server reads from classes

### 1.1 Where JDK and classpath classes come from
- `groovy.java.home` is **never read by the Java server**. Only the VS Code extension reads it, to
  pick the `java` binary that launches the server: `vscode-extension/src/main/ts/utils/findJava.ts:30-63`
  (setting, then `JAVA_HOME`, then `PATH`; an invalid setting gives no fallback, lines 38-40).
  `README.md:19` documents it. So in Java "the JDK" = the JVM the server runs on.
- `groovy.classpath` is read in `GS/GroovyServices.java:188-205`. `GS/config/CompilationUnitFactory.java:129-158`
  expands it: a folder (or `dir/*`) adds every `*.jar` directly inside it (not recursive, and loose
  `.class` folders are ignored); a file is kept only if it ends in `.jar`; missing paths are dropped.
- The loader is `new GroovyClassLoader(ClassLoader.getSystemClassLoader().getParent(), config, true)`
  (`CompilationUnitFactory.java:74`): its parent is the platform loader, so the server's own jar
  (Groovy, lsp4j, gson, ClassGraph) is not visible through it; JDK classes are.
- Groovy 4.0.26 (`build.gradle`) resolves a class name by first trying ASM decompilation of
  `loader.getResource("a/b/C.class")`, then class loading
  (https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ClassNodeResolver.java#L188-L200,
  https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ClassNodeResolver.java#L244-L275).
  Exception: ~37 core types (`Object`, `String`, `List`, `Map`, `Integer`, `Closure`, `GString`,
  `Script`, `Iterator`, `Class`, `Number`, `BigDecimal`...) come from `ClassHelper.make`, which
  returns reflection-backed nodes from the server's own JVM
  (https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/ClassHelper.java#L86-L95,
  https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/ClassHelper.java#L294-L306).

### 1.2 Class-index for completion (ClassGraph)
`GS/GroovyServices.java:426-428`:
`new ClassGraph().overrideClassLoaders(classLoader).enableClassInfo().enableSystemJarsAndModules().scan()`.
- Only used in `GS/providers/CompletionProvider.java`: `getAllClasses()` and `getPackageInfo()`
  (lines 195-196, 458); per class `getName()`, `getSimpleName()`, `getPackageName()` (214-219,
  468-477) and `isInterface()` / `isEnum()` for the item kind (504-511). Packages: `getName()` (199-207).
- Defaults matter: only **public** classes are scanned unless `ignoreClassVisibility()` is called
  (https://github.com/classgraph/classgraph/blob/classgraph-4.8.179/src/main/java/io/github/classgraph/ClassGraph.java#L221-L227).
- `overrideClassLoaders` "also causes modules not to be scanned"
  (https://github.com/classgraph/classgraph/blob/classgraph-4.8.179/src/main/java/io/github/classgraph/ClassGraph.java#L604-L617),
  while `enableSystemJarsAndModules` asks for `java.*`/`javax.*`/`jdk.*`/`sun.*` packages
  (same file, L1375-L1388). Whether JDK 9+ module classes end up in the index is therefore
  **unclear from the docs; record it** (e.g. complete `import java.util.Arr`) before porting.
- `ClassInfo.getSimpleName()` is "everything after the last '.'", so a nested class shows as
  `Map$Entry` (https://github.com/classgraph/classgraph/blob/classgraph-4.8.179/src/main/java/io/github/classgraph/ClassInfo.java#L1124-L1130).

### 1.3 Compiler nodes the providers use (ClassNode / MethodNode / FieldNode / PropertyNode)
| Use | Data | file:line |
|---|---|---|
| Hover / signature label for classes | package, `isSyntheticPublic`, `isAbstract`, `isInterface`, `isEnum`, simple name, `getSuperClass()` (unless `java.lang.Object`; no interfaces, no generics) | `GS/util/GroovyNodeToStringUtils.java:36-70` |
| Method label | `isPublic/isProtected/isPrivate`, `isSyntheticPublic`, `isStatic`, `isFinal`, return type **simple name**, name, params | `GroovyNodeToStringUtils.java:81-111` |
| Constructor label | declaring class name + params | `GroovyNodeToStringUtils.java:72-79` |
| Param / field label | field modifiers (public/protected/private/final/static), type simple name, **parameter name** | `GroovyNodeToStringUtils.java:113-160` |
| Member completion | walks `getFields()`/`getProperties()`/`getMethods()`, filters on `isStatic`; for an interface walks `getInterfaces()`, otherwise only `getSuperClass()` (a class's interfaces are skipped) | `GS/compiler/util/GroovyASTUtils.java:176-292` |
| Bug to port as-is (ADR-005) | `getPropertiesForLeftSideOfPropertyExpression` always returns an empty list | `GroovyASTUtils.java:251` |
| Item fields | name, kind (`isInterface`/`isEnum`, method, field vs property) | `CompletionProvider.java:278-343`, `GS/util/GroovyLanguageServerUtils.java:92-120` |
| Signature help | `getMethods(name)`, `getDeclaredConstructors()`, `getParameters()` | `GroovyASTUtils.java:359-375`, `GS/providers/SignatureHelpProvider.java:86-107` |
| Overload choice | param types, `equals`, `isDerivedFrom` (superclass chain) | `GroovyASTUtils.java:381-436` |
| Expression types | `getReturnType()`, field/property type, array `getComponentType()` | `GroovyASTUtils.java:294-357` |
| Property/field lookup | `getProperty(name)`, `getField(name)` | `GroovyASTUtils.java:160-174` |
| Docs | `getGroovydoc()` is source-only; empty for class files | `CompletionProvider.java:184,292,311,334`, `GS/providers/HoverProvider.java:73-77` |
| Definition | only nodes found in `ast.getClassNodes()` (source files); class-file nodes give nothing | `GroovyASTUtils.java:148-158` |

Not used anywhere in `GS`: `getGenericsTypes`, `getInnerClasses`, `getOuterClass`, annotations,
exceptions, constant values. Generic signatures only matter indirectly (what a return type resolves
to). For class files Groovy creates **no PropertyNodes** (only fields/methods/constructors):
https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/decompiled/DecompiledClassNode.java#L230-L254.
Decompiled classes include private and synthetic methods and private fields (only `<clinit>` is
dropped): https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/decompiled/AsmDecompiler.java#L146-L152.

**Minimum Rust model per class:** binary name, access flags (public/abstract/interface/enum/
synthetic), superclass, interfaces, InnerClasses (to map `A$B` and nested modifiers), Signature
(class, method, field), per field: name, flags, descriptor+Signature; per method/ctor: name, flags,
descriptor+Signature, parameter names (see section 5).

## 2. Crates for parsing `.class` files

| Crate | Latest | License | Signature | MethodParameters | InnerClasses | Class versions | Notes |
|---|---|---|---|---|---|---|---|
| `cafebabe` | 0.9.0 (2025-06-03) | 0BSD | raw string | yes | yes | no upper limit | zero-copy `Cow`, `ParseOptions::parse_bytecode(false)` skips code. https://crates.io/crates/cafebabe, https://docs.rs/cafebabe/0.9.0 |
| `classfile-parser` | 0.3.8 (2024-10-10) | MIT | no typed parser | yes | no typed parser | no limit | nom-based; raw `AttributeInfo` for most attributes. https://crates.io/crates/classfile-parser |
| `ristretto_classfile` | 0.36.0 (2026-12-06) | Apache-2.0 OR MIT | yes (+verifier) | yes | yes | **rejects majors past Java 27** (`InvalidVersion`) | MSRV 1.100.1; very active. https://docs.rs/crate/ristretto_classfile/0.36.0/source/src/version.rs |
| `noak` | 0.7.0 (2026-07-10) | MIT OR Apache-2.0 | yes | yes | yes | no limit (only magic check) | lazy decoder; GitLab. https://crates.io/crates/noak, https://gitlab.com/frozo/noak |
| `jclassfile` | 0.7.0 (2026-12-02) | MIT | yes | yes | yes | reads any `major_version` | part of rusty-jvm. https://crates.io/crates/jclassfile, https://github.com/hextriclosan/rusty-jvm/tree/main/jclassfile |

None of them parse the generic signature grammar into a type tree except ristretto's verifier; plan
on a ~200-line parser for JVMS 4.7.9.1 (https://docs.oracle.com/javase/specs/jvms/se25/html/jvms-4.html#jvms-4.7.9.1).
Attribute definitions: Signature https://docs.oracle.com/javase/specs/jvms/se25/html/jvms-4.html#jvms-4.7.9,
InnerClasses https://docs.oracle.com/javase/specs/jvms/se25/html/jvms-4.html#jvms-4.7.6,
MethodParameters https://docs.oracle.com/javase/specs/jvms/se25/html/jvms-4.html#jvms-4.7.24,
LocalVariableTable https://docs.oracle.com/javase/specs/jvms/se25/html/jvms-4.html#jvms-4.7.13,
version numbers (major 65 = Java 21, 69 = Java 25) https://docs.oracle.com/javase/specs/jvms/se25/html/jvms-4.html#jvms-4.1.
**[local]** `java.util.ArrayList` in OpenJDK 25 is major 69.

## 3. Reading jars

- `zip` 9.9.0 (2026-11-28), MIT, MSRV 1.89, repo zip-rs/zip2; pick `default-features = false,
  features = ["deflate-flate2-zlib-rs"]` (jars use stored/deflate only)
  (https://crates.io/crates/zip, https://github.com/zip-rs/zip2). `rc-zip` 5.4.1 is a sans-I/O
  alternative (https://crates.io/crates/rc-zip).
- Multi-release jars: manifest `Multi-Release: true`, overrides under `META-INF/versions/N/`
  (https://docs.oracle.com/en/java/javase/25/docs/specs/jar/jar.html#multi-release-jar-files,
  https://openjdk.org/jeps/238). The JDK's `URLClassPath` (behind `GroovyClassLoader`) opens jars
  with `JarFile.runtimeVersion()`, so the Java server sees the version for **its own JVM**
  (https://github.com/openjdk/jdk/blob/master/src/java.base/share/classes/jdk/internal/loader/URLClassPath.java#L689-L706).
  The `zip` crate does not do this; implement: for each name, take the highest
  `META-INF/versions/N/<name>` with N <= the selected JDK's feature version, else the root entry.
  Skip `module-info.class` and `META-INF/versions/*` when indexing names.
- Cost: read only the central directory up front; decompress a class only on first lookup.

## 4. Reading the JDK

### 4.1 JDK 9+ `lib/modules` (jimage)
Format, from `imageFile.hpp` (https://github.com/openjdk/jdk/blob/master/src/java.base/share/native/libjimage/imageFile.hpp#L40-L148)
and `jdk.internal.jimage`:
- **Header**, 7 u32 = 28 bytes: magic `0xCAFEDADA`, version (major<<16 | minor), flags, resource
  count, table length, locations size, strings size
  (https://github.com/openjdk/jdk/blob/master/src/java.base/share/classes/jdk/internal/jimage/ImageHeader.java#L57-L60).
  **Native byte order**: detect by reading the magic both ways (imageFile.hpp L143-L148).
  **[local]** Fedora JDK 25 file starts `dada feca`, i.e. little endian, version 1.0, 30384 resources.
- **Index** = header, redirect table (i32 x table length), offsets (u32 x table length), location
  attribute bytes, strings (NUL-terminated modified UTF-8, offset 0 = "")
  (https://github.com/openjdk/jdk/blob/master/src/java.base/share/classes/jdk/internal/jimage/ImageHeader.java#L174-L199).
  Resources start right after the index; `ATTRIBUTE_OFFSET` counts from there.
- **Lookup**: perfect hash: `redirect[hash(path, 0x01000193) % len]`; 0 = missing, negative = direct
  index `-1 - r`, positive = new seed; then verify the location's module/parent/base/extension
  against the path (imageFile.hpp L93-L110; hash function:
  https://github.com/openjdk/jdk/blob/master/src/java.base/share/classes/jdk/internal/jimage/ImageStringsReader.java#L41-L117,
  note it hashes UTF-8 bytes, NUL as `C0 80`). A full listing (what we need for the class index)
  just iterates the offsets table
  (https://github.com/openjdk/jdk/blob/master/src/java.base/share/classes/jdk/internal/jimage/BasicImageReader.java#L322-L330).
- **Location attributes**: byte stream; header byte = kind (high 5 bits), length-1 (low 3 bits),
  big-endian value; kinds END, MODULE, PARENT, BASE, EXTENSION, OFFSET, COMPRESSED, UNCOMPRESSED
  (imageFile.hpp L199-L245) and, new in format **1.1**, `ATTRIBUTE_PREVIEW_FLAGS` = 8 with
  `META-INF/preview/` resources
  (https://github.com/openjdk/jdk/blob/master/src/java.base/share/classes/jdk/internal/jimage/ImageLocation.java#L44-L102).
  Format version: 1.0 in JDK 21-26, **1.1 in JDK 27**
  (https://github.com/openjdk/jdk21u/blob/master/src/java.base/share/classes/jdk/internal/jimage/ImageHeader.java#L41-L42,
  https://github.com/openjdk/jdk26u/blob/master/src/java.base/share/classes/jdk/internal/jimage/ImageHeader.java,
  https://github.com/openjdk/jdk27u/blob/master/src/java.base/share/classes/jdk/internal/jimage/ImageHeader.java).
- **Compression** (only in images made with `jlink --compress`): resource starts with a 29-byte
  header, magic `0xCAFEFAFA`, sizes, decompressor name offset, terminal flag; headers can be stacked
  (https://github.com/openjdk/jdk/blob/master/src/java.base/share/classes/jdk/internal/jimage/decompressor/CompressedResourceHeader.java#L45-L58).
  Decompressors: `zip` (zlib) and `compact-cp` (string sharing, rewrites the constant pool)
  (https://github.com/openjdk/jdk/tree/master/src/java.base/share/classes/jdk/internal/jimage/decompressor).
- Module names come from the `/modules/<module>/...` prefix; `/packages/...` entries map packages to
  modules (https://github.com/openjdk/jdk/blob/master/src/java.base/share/classes/jdk/internal/jimage/ImageReader.java).

Rust crates:
| Crate | Latest | License | Versions | Compression | Notes |
|---|---|---|---|---|---|
| `jimage-rs` | 0.0.5 (2026-10-17) | MIT | 1.0 and 1.1, both endians | `zip` only | iterator over names. https://crates.io/crates/jimage-rs, https://docs.rs/crate/jimage-rs/0.0.5/source/src/header.rs |
| `ristretto_jimage` | 0.36.0 (2026-12-06) | Apache-2.0 OR MIT | **1.0 only; rejects attribute kind 8** | `zip` only | reader + writer, mmap. https://crates.io/crates/ristretto_jimage, https://docs.rs/crate/ristretto_jimage/0.36.0/source/src/header.rs |
| `jimage` / `jimage-sys` | 0.2.4 (2022) | - | - | - | FFI to `jimage.dll`, Windows only; skip. https://crates.io/crates/jimage |

Writing our own reader is small: ~300 lines for header, index, attribute decoding, listing and the
`zip` decompressor (flate2); `compact-cp` would add ~300 more and is only needed for custom jlink
images. Recommended: own reader, or vendor `jimage-rs` after checking it on JDK 17/21/25/27.

### 4.2 Alternatives
- `jmods/*.jmod`: 4-byte header `JM 01 00` then a zip; classes under `classes/`
  (https://github.com/openjdk/jdk/blob/master/src/java.base/share/classes/jdk/internal/jmod/JmodFile.java#L46-L84).
  **May be absent**: JEP 493 lets vendors ship a JDK without jmods
  (https://openjdk.org/jeps/493). **[local]** Fedora's JDK 25 has no `jmods/` folder.
- `lib/ct.sym`: a zip that javac uses for `--release`
  (https://github.com/openjdk/jdk/blob/master/src/jdk.compiler/share/classes/com/sun/tools/javac/platform/JDKPlatformProvider.java#L110,
  L270-L300). **[local]** entries are `<release letters>/<module>/<pkg>/<Class>.sig` (e.g.
  `LMNOP/java.base/java/util/ArrayList.sig`; base-36 letters, P = 25), 10.9 MB, 20676 files, and
  includes the running release. `.sig` files are class files without code, so **no
  LocalVariableTable**, and only exported API, so the class set differs from what Groovy sees.
  Part of `jdk.compiler`, so a JRE has no `ct.sym`.
- JDK 8: `jre/lib/rt.jar` (plus other `jre/lib/*.jar` and `jre/lib/ext/*.jar`); removed in JDK 9
  (https://openjdk.org/jeps/220). It is a normal jar: reuse the jar reader.

### 4.3 JDK discovery and "no JDK"
Order to mirror `findJava.ts:30-63`: `groovy.java.home` (no fallback if set but invalid), then
`JAVA_HOME`, then `java` on `PATH` (resolve symlinks, go up two levels). Detect the layout by file:
`lib/modules` (9+), `jre/lib/rt.jar` or `lib/rt.jar` (8). Read the feature version from the
`release` file (`JAVA_VERSION="25.0.1"`). The Java server can never run without a JDK; the VS Code
extension refuses to start (`vscode-extension/src/main/ts/extension.ts:106-117`). For Rust, with no
JDK: keep serving, treat `java.*` types as unresolved (Groovy reports "unable to resolve class"),
and log one warning. Do not bundle JDK classes (license and size).

## 5. Parameter names

- javac writes `MethodParameters` only with `-parameters`; `LocalVariableTable` comes from `-g` and
  sits inside `Code`, so abstract, interface and native methods never have it
  (https://docs.oracle.com/javase/specs/jvms/se25/html/jvms-4.html#jvms-4.7.24,
  https://docs.oracle.com/javase/specs/jvms/se25/html/jvms-4.html#jvms-4.7.13,
  https://docs.oracle.com/en/java/javase/25/docs/specs/man/javac.html).
- OpenJDK builds its own classes with `-g`
  (https://github.com/openjdk/jdk/blob/master/make/common/JavaCompilation.gmk#L277), so JDK classes
  usually **do** carry LocalVariableTable, unless stripped by `jlink --strip-debug`
  (https://docs.oracle.com/en/java/javase/25/docs/specs/man/jlink.html). **[local]** `ArrayList`:
  51 LocalVariableTable, 0 MethodParameters; `java.util.List`: LVT only on default methods.
- **What the Java server shows** (it ignores LocalVariableTable entirely):
  - decompiled classes (all classpath and most JDK classes): MethodParameters name, else
    `param0`, `param1`, ...
    (https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/decompiled/MemberSignatureParser.java#L113-L125,
    https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/decompiled/AsmDecompiler.java#L179-L182);
  - the `ClassHelper` core types (`String`, `List`, `Map`, `Object`...): reflection
    `Parameter.getName()`, which synthesizes `arg0`, `arg1`, ...
    (https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/vmplugin/v8/Java8.java#L582-L590,
    https://docs.oracle.com/en/java/javase/25/docs/api/java.base/java/lang/reflect/Parameter.html#getName()).
  So hover on `"x".substring(1)` shows `int arg0`, on `new ArrayList().add(...)` shows `Object param0`
  (to confirm by recording). Signature help labels use the same names
  (`SignatureHelpProvider.java:94-99`).

## 6. Recommendation and traps

**Recommendation**
1. Class files: `cafebabe` (0BSD, zero-copy, no version ceiling, lazy code skipping) or `noak`;
   add our own generic-signature parser. Avoid `ristretto_classfile` as the reader because it
   rejects future class versions and needs Rust 1.100.
2. Jars: `zip` with deflate only, plus our own multi-release resolution.
3. JDK 9+: own jimage reader (or vendored `jimage-rs`), accept 1.0 and 1.1, both byte orders,
   ignore unknown attribute kinds and `META-INF/preview/`; fall back to `jmods/`, then (degraded)
   `ct.sym`. JDK 8: `rt.jar` via the jar reader.
4. One `ClassPath` trait (`list_classes()`, `read(binary_name)`) for jimage/jar/jmod; build a
   name-only index at startup (for completion) and parse classes lazily on first use, cached by
   (path, mtime).
5. Parameter names: match Java (`param0` / `arg0` rule above) until cutover; showing LVT names
   is a later, user-approved improvement (ADR-005).

**Traps**
- The Java server's JDK is the JVM it runs on, not a value it reads; the Rust server must apply
  the extension's discovery rules itself (section 4.3).
- Core types come from the server JVM by reflection: different parameter names (`arg0`) than
  decompiled classes (`param0`).
- ClassGraph scans public classes only; JDK module scanning under `overrideClassLoaders` is
  unclear (record it); nested classes appear as `Outer$Inner`.
- Decompiled member lists include private and synthetic (bridge) methods; completion dedups by name,
  so overload order and which one wins matter for kind and docs.
- Member walk skips a class's interfaces (default methods are missing) and properties are always
  empty (`GroovyASTUtils.java:251`); port both as-is.
- `groovy.classpath` folders add only `*.jar` directly inside; class folders are ignored.
- jimage is native-endian and version 1.1 since JDK 27; both popular Rust readers fail on one of
  these cases (table in 4.1).
- Multi-release jars resolve per the selected JDK version, not the newest entry.
- Class file version ceilings in parsers turn a new JDK into "no classes": never hard-fail on an
  unknown major; parse what you can.
- `ct.sym` has no code, no LVT, only exported packages; use it only when nothing else exists.
