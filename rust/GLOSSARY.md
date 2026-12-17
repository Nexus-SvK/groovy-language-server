# Glossary

The original's domain terms, what they mean, and their names in Rust. Add entries as units bring
new terms. Rust names marked *(planned)* are not written yet.

| Term (Java) | Meaning | Rust name |
| --- | --- | --- |
| `GroovyLanguageServer` | Entry point; starts the LSP launcher on stdio and declares capabilities. | `app` crate `main` *(planned)* |
| `GroovyServices` | Text document and workspace services: tracks files, compiles, dispatches to providers, publishes diagnostics. | `server::Services` *(planned)* |
| Compilation unit (`GroovyLSCompilationUnit`) | The set of Groovy sources compiled together, plus class loader and config. | `frontend::Workspace` *(planned)* |
| `CompilationUnitFactory` | Builds the compilation unit from workspace files, open documents and `groovy.classpath`. | `frontend::WorkspaceBuilder` *(planned)* |
| `Phases.CANONICALIZATION` | The Groovy compiler phase the server compiles to: parsing, AST conversion, semantic analysis (type resolution), canonicalization. | `frontend::analyze` *(planned)* |
| `ASTNodeVisitor` | Walks the AST and indexes every node by URI with its parent, for position lookups. | `frontend::NodeIndex` *(planned)* |
| `FileContentsTracker` | Holds open documents' text and the set of changed URIs. | `server::Documents` *(planned)* |
| Provider (`*Provider`) | One LSP feature computed from the AST (completion, hover, ...). | `features::<name>` *(planned)* |
| `groovy.java.home` | Setting: JDK whose classes are visible to resolution and completion. | `Config::java_home` *(planned)* |
| `groovy.classpath` | Setting: jars and folders added to the classpath. | `Config::classpath` *(planned)* |
| ClassGraph scan result | Index of classes on the classpath and JDK, used for class-name completion. | `classpath::ClassIndex` *(planned)* |
| Groovydoc | `/** */` doc comments attached to declarations, shown in hover and completion. | `frontend::Doc` *(planned)* |
