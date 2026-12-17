# Groovy 4.0.26 semantic analysis up to CANONICALIZATION: what the Rust front end must reproduce

Scope: the Java server calls `compilationUnit.compile(Phases.CANONICALIZATION)` (`src/main/java/net/prominic/groovyls/GroovyServices.java:460-475`) and then walks the AST with `ASTNodeVisitor`. This note records what Groovy 4.0.26 has done to the AST by that point, and which of those facts the providers actually read.
Sources: apache/groovy at tag `GROOVY_4_0_26` (bracketed keys link to the reference list at the end) and groovy-lang.org. Server code is cited as `path:line`, relative to `src/main/java/net/prominic/groovyls/`.

## 0. Three things that matter more than anything else

1. **Errors never stop the pipeline, except a parse error.** `GroovyLSCompilationUnit` installs `LanguageServerErrorCollector` (`compiler/control/GroovyLSCompilationUnit.java:44`), whose `failIfErrors()` does nothing (`compiler/control/LanguageServerErrorCollector.java:47`). Upstream, `failIfErrors` is what throws ([EC290]). It is called after every phase operation ([CU910], [CU980]) and by `addFatalError` ([EC146]). So resolve errors, scope errors and similar never abort compilation, and every later phase operation still runs.
2. **A parse error aborts the whole compile, and the broken file has no AST.** `AstBuilder.buildAST` turns any failure into a `CompilationFailedException` and throws it ([AB260], [AB4665]). `SourceUnit.buildAST` catches only `SyntaxException` ([SU253]), so the exception escapes. It escapes through the CONVERSION loop that calls `SourceUnit::buildAST` for all sources ([CU660]) and then out of `compile()`. The server catches and ignores it (`GroovyServices.java:469`). Consequences:
   - the broken source keeps `ast == null`, and `ASTNodeVisitor.visitSourceUnit` then records an empty node list for it (`compiler/ast/ASTNodeVisitor.java:303-314`);
   - sources that come later in the `LinkedHashMap` ([CU96]) are not parsed;
   - no source reaches resolution in that run.

   Providers therefore return nothing for that file. Only the syntax diagnostic is published.
3. **Verifier does not run.** `Verifier` runs only inside the `classgen` operation, which is registered at CLASS_GENERATION ([CU305], [CU743]). That means no generated getters or setters, no default constructor (`addDefaultConstructor` [VE266]) and no field-initialiser moving ([VE1123]). For example, `ClassNode.getDeclaredConstructors()` is empty for a class that declares none. `SignatureHelpProvider` and `getMethodOverloadsFromCallExpression` (`compiler/util/GroovyASTUtils.java:366-371`) see exactly what the source declares.

## 1. Phase operations run up to CANONICALIZATION

Phase numbers: INITIALIZATION=1, PARSING=2, CONVERSION=3, SEMANTIC_ANALYSIS=4, CANONICALIZATION=5 ([PH26]). The doc describes them at https://groovy-lang.org/metaprogramming.html#_compilation_phases_guide. Operations run in registration order inside each phase ([CU186], [CU700]). With the server's config (no customizers, `config/CompilationUnitFactory.java:115-125`), the list is:

| Phase | Operation | Effect the providers can see |
|---|---|---|
| PARSING | `SourceUnit::parse` [CU187] | With the Antlr4 plugin this only buffers the text. `parseCST` returns `null` ([AP40]). |
| CONVERSION | `SourceUnit::buildAST` for all sources, before any op [CU660] | Builds the `ModuleNode`. The real parse happens here (SLL first, then a retry in LL mode [AB200]). |
| CONVERSION | `convert` + `CompileUnit.addModule` [CU189] | Registers the module's classes for `resolveFromCompileUnit`. |
| CONVERSION | `EnumVisitor` [CU197] | Enums get `$VALUES`, `values()`, `valueOf()`, `next()`, `previous()`, `$INIT` and `MIN_VALUE`/`MAX_VALUE`, **all marked synthetic** ([EV85]), so `ASTNodeVisitor.pushASTNode` skips them (`compiler/ast/ASTNodeVisitor.java:141-158`). They still show up in `getMethods()`/`getFields()`, for example in completion. |
| SEM_ANALYSIS | `ResolveVisitor` phase 1, then all class headers [CU202] | Resolves imports, superclass, interfaces and anonymous inner superclasses ([RV1231]). |
| SEM_ANALYSIS | `ResolveVisitor` phase 2, then the class bodies [CU214] | **Runs `VariableScopeVisitor` first** ([RV1310]), then resolves all member and expression types and rewrites expressions (§2.4). |
| SEM_ANALYSIS | `StaticImportVisitor` [CU225] | Rewrites some calls and variables (§2.5). |
| SEM_ANALYSIS | `InnerClassVisitor`, `GenericsVisitor`, `AnnotationCollectorTransform.ClassChanger` [CU230] | Inner-class plumbing such as `this$0`, mostly synthetic. Generics checks only add errors. |
| SEM_ANALYSIS | AST-transform collection, plus `StaticVerifier` [CU325], [AT216] | Local and global AST transforms run at their declared phases, for example `@TupleConstructor` at CANONICALIZATION. **They can add methods and constructors.** The Rust port must either ignore annotations (a documented divergence) or special-case common ones. |
| CANONICALIZATION | `TraitComposer.doExtendTraits` [CU247] | Copies trait methods into implementing classes. |
| CANONICALIZATION | "Compilation incomplete" check [CU251] | Not a `SyntaxErrorMessage`, so the server ignores it. |
| CANONICALIZATION | `InnerClassCompletionVisitor`, `EnumCompletionVisitor` [CU334] | Synthetic plumbing. |

The **script class** is created when the parser runs, not by a phase operation. `ModuleNode.getClasses()` lazily creates it when there are top-level statements or methods ([MN88]).
- **Name:** package prefix plus the file name without its extension, passed through `encodeAsValidClassName` ([MN289]). The script class page is https://groovy-lang.org/structure.html#_script_class.
- **Shape:** superclass `groovy.lang.Script` (or the config base class), `isScript()` true ([MN289]).
- **Members:**
  - `public static void main(String[] args)`;
  - `public Object run()`, whose body is the module statement block (`setIsScriptBody`);
  - a no-argument constructor and a `(Binding context)` constructor;
  - every top-level `def foo(){}` as a method ([MN341]).
- **Positions:** none of these generated members has a source position (line `-1`), so position lookups and symbols drop them (`GroovyLanguageServerUtils.java:144-152`). They are **not** synthetic, though, so `ClassNode.getMethods()` returns `main` and `run` (completion, `providers/CompletionProvider.java:389`).
- **Class position:** `AstBuilder.configureScriptClassNode` spans the script `ClassNode` from the first statement to the last one ([AB4639]).
- **Empty script:** the body becomes `return null` ([AB293]).

Properties: `AstBuilder.declareProperty` creates a `PropertyNode` plus a backing `FieldNode` that is `private` and **synthetic** in classes, though not in interfaces ([AB2071]). The `PropertyNode` is `ACC_PUBLIC`.

Implicit `this`: a bare call `foo()` is a `MethodCallExpression` whose object is `VariableExpression("this")` with `isImplicitThis()` true. This comes from the parser, not from Verifier ([SI246]).

## 2. Type resolution rules (ResolveVisitor + ClassNodeResolver)

### 2.1 Resolution order for a simple or qualified name: `resolve(type)` [RV387]

1. Resolve generic arguments first.
2. Primary (source) nodes and already-resolved nodes return at once. Arrays resolve their component, then call `makeArray`.
3. **Generic placeholder.** If the name is in `genericParameterNames` (class type parameters, and method type parameters in `visitConstructorOrMethod` [RV301]), the node is redirected to the type variable's bound and `isGenericsPlaceHolder()` becomes true. Static members do not see class type variables (`canSeeTypeVars`, [RV296]).
4. The **current class's own simple name** redirects to `currentClass`.
5. `resolveNestedClass` [RV433]: `Outer$Name` along the current class's superclass chain and its outer classes.
6. `resolveFromModule` [RV681]:
   - First, the name with the module's package prepended is matched against classes **in the same file**.
   - Then aliases and explicit imports (`resolveAliasFromModule` [RV612]). A full match redirects to the imported type. A partial match `Imp.Inner` is tried as `Imp$Inner`. The aliasing doc is https://groovy-lang.org/structure.html#_import_aliasing.
   - Then **the same package** (`pkg.Name`) through `ConstructedClassWithPackage`.
   - Then static imports and static star imports of static nested types.
   - Then star imports (`import a.b.*` and `import a.B.*`), in declaration order.
   - The first hit wins. `ambiguousClass` only reports an error when the two names are identical ([RV604]).
7. `resolveFromCompileUnit` [RV592]: any class with that FQN in **any source of the unit**, for example another workspace file.
8. Default imports (only when the name has no package and the type is not a `LowerCaseClass`) [RV530]:
   - `java.lang.`, `java.util.`, `java.io.`, `java.net.`, `groovy.lang.`, `groovy.util.`, tried in that order ([RV97]);
   - then the hard-coded `BigInteger` and `BigDecimal` ([RV530]).

   The list matches https://groovy-lang.org/structure.html#_default_imports.
9. `resolveToOuter` [RV770]: `ClassNodeResolver.resolveName` loads from the classpath. It uses ASM "decompiled" class nodes by default ([CNR188], [CNR244]) and falls back to class loading or a `Name.groovy` script lookup.
   - **Note:** in a file that *has* a package, a **simple** name is not looked up as top-level on the classpath (`!hasPackageName() || name.contains('.')`, [RV770]).
   - `LowerCaseClass` names (a lowercase first letter) are never looked up ([RV770]).
10. If all of that fails: `resolveToInner` retries `a.B.C` as `a.B$C`, `a$B$C`, and so on ([RV358]). Static-inner fallback `a.B.C` → `a.B$C` ([RV503]).

### 2.2 What an unresolved class becomes

`resolveOrFail` adds an error and **leaves the `ClassNode` as it was** ([RV344]): no redirect, `isResolved()` false, and the name as written (for example `Foo` or `a.Foo`). The temporary package prefix is removed again ([RV716]). The message is `"unable to resolve class " + type.toString(false) + msg`. For annotations, `msg` is `" for annotation"` ([RV1204]). Import, static-import and static-star-import failures use the message `unable to resolve class <name>` on the import's type node ([RV1231]). A failed star import is silently ignored ([RV1231]).

### 2.3 Which AST node carries the error range (`node` argument)

| Error site | `node` |
|---|---|
| field / property type | the `FieldNode`/`PropertyNode` ([RV274]) |
| method **return type** | the whole `MethodNode` ([RV301]) |
| parameter and `throws` types | the type `ClassNode` itself ([RV301]) |
| superclass / interfaces | the whole **class** `ClassNode` ([RV1231]) |
| anonymous inner superclass | the `InnerClassNode` [RV1231] |
| `new Foo()` | the `ConstructorCallExpression` ([RV1133]) |
| `Foo x = …` | the `VariableExpression` ([RV1005]) |
| catch / for-in variable type | the `CatchStatement` / `ForStatement` ([RV1369], [RV1378]) |
| closure parameter types | the type node ([RV1116]) |
| other expression types | the expression ([RV817]) |

An anonymous inner class's superclass is resolved in both phases ([RV1231]), so a failure there may be reported twice.

### 2.4 Expression rewrites done by ResolveVisitor (the AST node class changes)

- **Variable to class.** A `VariableExpression` whose accessed variable is a `DynamicVariable` and whose name resolves to a class becomes a `ClassExpression` with the same position. The name is also removed from the scopes' referenced class variables ([RV1005]). Lowercase names are tried only through explicit imports.
- **Property chain to class.** A `PropertyExpression` chain `a.b.C` (rightmost part capitalised, no `this`/`super`, no `.class`) is resolved as an FQN and becomes a `ClassExpression`. `Outer.Inner` is resolved through nested-class lookup ([RV826], [RV913]). `Type.class` collapses to `ClassExpression(Type)` ([RV887]). `ResolveVisitor` rebuilds the `PropertyExpression` and copies its source position.
- **Declarations.** The declared type is resolved, but a plain *use* of a variable is not ([RV1005]).

### 2.5 StaticImportVisitor rewrites

- A `VariableExpression` bound to a `DynamicVariable` that matches a static import becomes a `PropertyExpression(ClassExpression(T), name)` or a static accessor call ([SI221]).
- A `MethodCallExpression` with implicit `this` and no matching instance method may become a `StaticMethodCallExpression`, either to a statically imported method or to a static method of the current class, when not in a closure ([SI246]).
- Otherwise the visitor builds a **new** `MethodCallExpression` with the same position ([SI246]).
- Provider impact: `GroovyASTUtils.getMethodOverloadsFromCallExpression` handles only `MethodCallExpression` and `ConstructorCallExpression` (`compiler/util/GroovyASTUtils.java:359-375`). Hover and definition on a call that was rewritten to `StaticMethodCallExpression` therefore return nothing in Java. Rust must match this.

### 2.6 Variable binding (VariableScopeVisitor, run from ResolveVisitor phase 2)

- **Declarations.** A declaration's `VariableExpression` gets `accessedVariable = itself` ([VS126]). Parameters are declared in the method or closure `VariableScope`. Locals are declared in the enclosing `BlockStatement` scope.
- **Uses** ([VS599]) look the name up, in order:
  1. declared variables, then referenced local variables, then referenced class variables, scope by scope;
  2. then class members through `findClassMember` ([VS172]), which checks for each class up the superclass chain **fields first, then properties**, then getter-style pseudo-properties (a synthetic `PropertyNode`), then interface constants;
  3. then outer classes.
  - Instance members are not visible from a static context.
  - In a **script class**, members are never bound when the context is not static (`!node.isScript()`, [VS252]). Top-level script variables are locals of `run()`, so script methods cannot see them.
  - Whatever remains unbound becomes a `DynamicVariable` ([VS260]).
- **Consequence:** inside a class, `name` (a property) binds to the **synthetic backing `FieldNode`**, not to the `PropertyNode`. Hover then prints `private String name`.
- **Errors** (also `SyntaxErrorMessage`s): `The current scope already contains a variable of the name x` ([VS146]) and `Cannot assign a value to final variable 'x'` ([VS301]).

## 3. AST facts the Java providers depend on (the minimum contract)

No static type checking runs; STC is opt-in through `@CompileStatic`/`@TypeChecked` (https://groovy-lang.org/semantics.html#static-type-checking). "Types" below are therefore the **syntactic and resolved types stored on the nodes**, plus the server's own small inference in `GroovyASTUtils.getTypeOfNode` (`compiler/util/GroovyASTUtils.java:294-357`).

### 3.1 Node inventory and tree shape (`compiler/ast/ASTNodeVisitor.java`)

- **Visit order.** The traversal is the `ClassCodeVisitorSupport` order. For each module it visits classes in `getClasses()` order (script class first, [MN93]), with imports re-visited per class (`:285-322`). For each class it visits:
  1. the unresolved superclass and interfaces, but only if they have a position (`:330-345`);
  2. annotations;
  3. fields, properties, constructors and methods, each with its parameters;
  4. all statements and expressions (`:420-903`).
- **Synthetic nodes are skipped** (`:141-158`). These include synthetic backing fields, EnumVisitor members and InnerClassVisitor members.
- **Parent links.** The parent is the enclosing pushed node (`getParent`). `DeclarationExpression` is visited as a `BinaryExpression`, so the declared `VariableExpression`'s parent is the declaration (`:823` is commented out). `getTypeOfNode` relies on this (`GroovyASTUtils.java:340-344`).
- **Positions.** Every node needs `line`, `column`, `lastLine` and `lastColumn`, 1-based with `-1` for none. They are converted by `GroovyLanguageServerUtils.createGroovyPosition` (`util/GroovyLanguageServerUtils.java:44-60`). `getNodeAtLineAndColumn` picks the containing node with the latest start, then the earliest end, then the deepest (`:190-245`). A Rust port must reproduce Groovy's exact node spans, for example the script class span and a property span equal to the declaration span.

### 3.2 Per provider and helper: the facts read

| Fact | Read at |
|---|---|
| `VariableExpression.getAccessedVariable()`: declared `VariableExpression`, `Parameter`, `FieldNode`, `PropertyNode`, or `DynamicVariable` (giving null) | `compiler/util/GroovyASTUtils.java:108-115` |
| `ClassNode` identity **by name** (`equals` compares `getText()`/redirect [CN708]) to map a type to a workspace `ClassNode` | `GroovyASTUtils.java:148-158` |
| `ClassExpression.getType()`, `ImportNode.getType()`, `ConstructorCallExpression.getType()` must be **resolved FQNs** | `GroovyASTUtils.java:88-93, 301-307, 368` |
| `DeclarationExpression.getVariableExpression().getOriginType()` (declared type, `def` gives dynamic Object) | `GroovyASTUtils.java:82-86` |
| `MethodNode.getReturnType()`, `Variable.getOriginType()` (type definition) | `GroovyASTUtils.java:127-133` |
| `Variable.isDynamicTyped()`, `hasInitialExpression()`/`getInitialExpression()`, the parent `DeclarationExpression.getRightExpression()` | `GroovyASTUtils.java:333-347` |
| `Expression.getType()` fallback for every other expression | `GroovyASTUtils.java:352-355` |
| `BinaryExpression` `[` with left `getType().isArray()`, then the component type | `GroovyASTUtils.java:295-300` |
| `ClassNode.getMethods(name)`, `getMethods()`, `getFields()`, `getProperties()`, `getProperty(n)`, `getField(n)`, `getSuperClass()`, `getInterfaces()`, `isInterface()`, `getDeclaredConstructors()`, `isDerivedFrom()`, **for JDK/classpath classes too** | `GroovyASTUtils.java:160-292, 359-435` |
| `Parameter.getType()` versus the argument's `Expression.getType()`, for overload scoring | `GroovyASTUtils.java:404-435` |
| `MethodNode.getVariableScope()` / `BlockStatement.getVariableScope().getDeclaredVariables()` | `providers/CompletionProvider.java:354-396` |
| `ModuleNode.getPackageName()`, `getImports()` (`ImportNode.getClassName()`), the last import or package node position | `providers/CompletionProvider.java:157-158, 411-416`; `GroovyASTUtils.java:438-463` |
| `ClassNode.getUnresolvedName()`, `getUnresolvedSuperClass()`, `getUnresolvedInterfaces()` | `providers/CompletionProvider.java:250-253` |
| Modifiers: `isPublic/Protected/Private/Static/Final/Abstract`, `isEnum`, **`isSyntheticPublic()`** (the parser sets it when no visibility keyword was written [AB1282], [AB1741]) | `util/GroovyNodeToStringUtils.java:36-157` |
| `getNameWithoutPackage()`, `getPackageName()`, `getName()` for display | `util/GroovyNodeToStringUtils.java:38-155`; symbol providers |
| `AnnotatedNode.getGroovydoc()` (Groovydoc enabled, `config/CompilationUnitFactory.java:119`) | `providers/HoverProvider.java:73-77`, completion, signature help |

Quirk to preserve: `getPropertiesForLeftSideOfPropertyExpression` always returns an empty list (`GroovyASTUtils.java:251`). Dot-completion lists properties only through their **backing fields** in `getFields()`, and those include `private` ones.

### 3.3 What `getType()` returns with no type checker (needed for hover and overload scoring)

| Expression | `getType()` | Source |
|---|---|---|
| `Expression` (default) | `ClassHelper.dynamicType()` = `java.lang.Object` plus a dynamic flag | [EX34], [CH193] |
| integer literal `1` | **primitive `int`** (`keepPrimitive=true`); `long` for `1L` | [AB3597], [CE49] |
| decimal `1.5` | `java.math.BigDecimal` (via `Numbers.parseDecimal`) | [AB3597] |
| `true`/`false` | `boolean`; `null` gives the dynamic Object | [AB3597] |
| `'s'` / `"s"` without `$` | `java.lang.String` (`ConstantExpression`) | [CE49] |
| `"a${b}"` | `groovy.lang.GString` | [GS39] |
| `[..]`, `[:]`, `{..}` | `java.util.List`, `java.util.Map`, `groovy.lang.Closure` | [LE42], [ME41], [CLE43] |
| `new Foo()` | the resolved `Foo` | [CCE34] |
| `foo()` (`MethodCallExpression`) | dynamic Object; `methodTarget` is never set before STC | [MCE209] |
| `VariableExpression` | the declared type (primitive types become their wrapper); `getOriginType()` keeps `int` | [VE53] |

So hover for `def x = "s"` prints **`String x`**. `variableToString` goes to `getTypeOfNode`, the variable is dynamic, so it reads the parent `DeclarationExpression`'s right side, a `ConstantExpression` of type `String`, and prints `getNameWithoutPackage()`. Further hover results:

| Declaration | Hover |
|---|---|
| `def n = 1` | `int n` |
| `def d = 1.5` | `BigDecimal d` |
| `def l = []` | `List l` |
| `def x` (no initialiser) | `Object x` (the right side is an `EmptyExpression`) |
| `def y = foo()` | the return type of the best-scored `foo` on the enclosing class (`this` maps to the enclosing class, `GroovyASTUtils.java:328-332`), or `Object` |

### 3.4 External (classpath/JDK) class model

`ClassNodeResolver` gives JDK and classpath classes lazily populated `ClassNode`s ([CNR122]). The providers call `getMethods()`, `getFields()` and so on on them, for example on `String` after `"s".`. The Rust port therefore needs a class-file reader (jars and the JDK `jmods`/`ct.sym`) that exposes, per class:
- name, modifiers, superclass and interfaces;
- methods (with return and parameter types and modifiers), fields and constructors.

Parameter names are not available from class files without `-parameters`. **Unverified:** what Groovy shows for them (likely `arg0`). Check it with a golden test before relying on it.

## 4. Diagnostics: which errors become diagnostics, and with what message, range and severity

- **Filter.** The server publishes only `SyntaxErrorMessage` errors (`GroovyServices.java:487`). `ExceptionMessage`, `SimpleMessage` and warnings are dropped. Diagnostics are grouped by `cause.getSourceLocator()` (`:501`).
- **Message.** The message is `SyntaxException.getMessage()` = `original + " @ line L, column C."` ([SE121]). `ClassCodeVisitorSupport.addError` appends **`'\n'` to the original** ([CCV263]), so resolver messages read `unable to resolve class Foo\n @ line 3, column 5.`.
- **Range.** The range is `(startLine-1, startCol-1)` to `(endLine-1, endCol-1)`, where `-1` becomes 0 and 0 stays 0 (`util/GroovyLanguageServerUtils.java:44-72`). A missing range falls back to `0:0` (`GroovyServices.java:490-494`).
- **Severity.** Severity is `cause.isFatal() ? Error : Warning` (`GroovyServices.java:499`). `GroovyException.fatal` defaults to `true`, but the `(message, false)` constructor, which every `SyntaxException(msg, l, c[, el, ec])` **without a cause** uses, sets it to `false` ([SE48], [GE41]). Hence:
  - **ResolveVisitor and VariableScopeVisitor errors are Warnings**, for example `unable to resolve class X` and duplicate variable. Their range is the node from §2.3.
  - **ANTLR parser errors are Warnings.** The LL-mode listener makes `SyntaxException(msg, line, charPos+1)`, a one-character range ([AB4665]). Messages come from `DescriptiveErrorStrategy`: `Unexpected input: '<text>'` for no-viable-alternative (the text runs from the start token to the offending token, with whitespace escaped), `Unexpected input: <token>` for an input mismatch, or the failed predicate's message ([DES44]).
  - **AstBuilder semantic syntax errors are Warnings**, for example `Unsupported for control`, `break statement is only allowed inside loops or switches` and `var cannot be used for type declarations`. They come from `createParsingFailedException(msg, ctx|node|token)`, which spans the context's first token to the end of its last token, or the node's span ([AB4665]).
  - **Lexer and grammar `require(...)` failures are Errors.** They are `GroovySyntaxError`s, wrapped as `SyntaxException(msg, cause, line, col)` with a one-character range ([AB4665], [SER58]).
- **Count.** At most **one** parse diagnostic per file. Parsing stops at the first error ([DES44], [GLL47]), and `collectSyntaxError` goes through `addFatalError` ([AB4665]). A second `ExceptionMessage` added for the wrapped `RecognitionException` ([AB4665]) is filtered out.
- **Ordering and duplicates.** Resolve errors use `addErrorAndContinue`, with no de-duplication and no tolerance cut-off ([EC95]). `addError` checks the tolerance (default 10, [CC481]) but the server's `failIfErrors` ignores it. One unresolved type used in N places therefore gives N Warnings.
- **Recommendation.** Lock down every message, range and severity above with golden tests recorded from the Java server. That matters most for ANTLR messages, which depend on the exact `getTokenErrorDisplay` text.

## References (all apache/groovy @ GROOVY_4_0_26)

[CU96]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L96
[CU186]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L186-L374
[CU187]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L187
[CU189]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L189-L195
[CU197]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L197-L200
[CU202]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L202-L212
[CU214]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L214-L223
[CU225]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L225-L228
[CU230]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L230-L245
[CU247]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L247-L249
[CU251]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L251-L282
[CU305]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L305
[CU325]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L325-L332
[CU334]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L334-L340
[CU660]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L654-L688
[CU700]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L690-L695
[CU743]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L743-L757
[CU910]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L893-L911
[CU980]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilationUnit.java#L926-L981
[PH26]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/Phases.java#L26-L45
[SU253]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/SourceUnit.java#L253-L266
[EC95]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ErrorCollector.java#L95-L112
[EC146]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ErrorCollector.java#L138-L149
[EC290]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ErrorCollector.java#L290-L294
[CC481]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/CompilerConfiguration.java#L481
[RV97]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L95-L97
[RV274]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L267-L294
[RV296]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L296
[RV301]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L301-L325
[RV344]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L344-L356
[RV358]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L358-L381
[RV387]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L387-L431
[RV433]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L433-L501
[RV503]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L503-L528
[RV530]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L530-L558
[RV592]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L592-L602
[RV604]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L604-L610
[RV612]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L612-L679
[RV681]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L681-L768
[RV716]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L700-L717
[RV770]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L770-L797
[RV817]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L799-L823
[RV826]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L826-L885
[RV887]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L887-L911
[RV913]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L913
[RV1005]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L1005-L1046
[RV1116]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L1111-L1127
[RV1133]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L1129-L1136
[RV1204]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L1203-L1204
[RV1231]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L1231-L1316
[RV1310]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L1309-L1316
[RV1369]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L1369
[RV1378]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ResolveVisitor.java#L1378
[CNR122]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ClassNodeResolver.java#L122-L140
[CNR188]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ClassNodeResolver.java#L188-L203
[CNR244]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/ClassNodeResolver.java#L244-L273
[SI221]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/StaticImportVisitor.java#L221-L244
[SI246]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/control/StaticImportVisitor.java#L246-L316
[VS126]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/classgen/VariableScopeVisitor.java#L126-L130
[VS146]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/classgen/VariableScopeVisitor.java#L132-L155
[VS172]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/classgen/VariableScopeVisitor.java#L172-L212
[VS252]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/classgen/VariableScopeVisitor.java#L243-L257
[VS260]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/classgen/VariableScopeVisitor.java#L214-L275
[VS301]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/classgen/VariableScopeVisitor.java#L301
[VS599]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/classgen/VariableScopeVisitor.java#L599-L604
[EV85]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/classgen/EnumVisitor.java#L85-L206
[VE266]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/classgen/Verifier.java#L228-L268
[VE1123]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/classgen/Verifier.java#L1123
[AT216]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/transform/ASTTransformationVisitor.java#L216-L242
[MN88]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/ModuleNode.java#L88-L98
[MN93]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/ModuleNode.java#L93
[MN289]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/ModuleNode.java#L289-L317
[MN341]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/ModuleNode.java#L341-L400
[CN708]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/ClassNode.java#L708-L719
[CH193]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/ClassHelper.java#L193-L197
[EX34]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/expr/Expression.java#L34
[CE49]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/expr/ConstantExpression.java#L45-L80
[GS39]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/expr/GStringExpression.java#L39
[LE42]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/expr/ListExpression.java#L42
[ME41]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/expr/MapExpression.java#L41
[CLE43]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/expr/ClosureExpression.java#L43
[CCE34]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/expr/ConstructorCallExpression.java#L34
[MCE209]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/expr/MethodCallExpression.java#L205-L212
[VE53]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/expr/VariableExpression.java#L53-L61
[CCV263]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/ast/ClassCodeVisitorSupport.java#L263
[SE48]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/syntax/SyntaxException.java#L40-L54
[SE121]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/syntax/SyntaxException.java#L120-L123
[GE41]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/codehaus/groovy/GroovyException.java#L23-L49
[AP40]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/Antlr4ParserPlugin.java#L40-L61
[AB200]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java#L200-L244
[AB260]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java#L246-L266
[AB293]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java#L288-L298
[AB1282]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java#L1282
[AB1741]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java#L1741
[AB2071]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java#L2071
[AB3597]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java#L3597-L3636
[AB4639]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java#L4639-L4655
[AB4665]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/AstBuilder.java#L4665-L4758
[DES44]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/internal/DescriptiveErrorStrategy.java#L44-L117
[GLL47]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/GroovyLangLexer.java#L46-L49
[SER58]: https://github.com/apache/groovy/blob/GROOVY_4_0_26/src/main/java/org/apache/groovy/parser/antlr4/SyntaxErrorReportable.java#L58
