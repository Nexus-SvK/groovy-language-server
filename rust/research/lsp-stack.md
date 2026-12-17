# LSP stack for the Rust rewrite

Research date: 2026-12-16. Every claim carries a source. `L4J` = `https://github.com/eclipse-lsp4j/lsp4j/blob/v0.12.0`,
`JRPC` = `L4J/org.eclipse.lsp4j.jsonrpc/src/main/java/org/eclipse/lsp4j/jsonrpc`, `SPEC` =
`https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/`.
Local Java paths are relative to `src/main/java/net/prominic/groovyls/`.

## 1. Rust options

| Crate | Latest | License | Model | lsp types it pins | Activity |
|---|---|---|---|---|---|
| tower-lsp | 0.20.0 (2023-08-11) | MIT OR Apache-2.0 | async (tokio/tower) | `lsp-types ^0.94.1` | last commit 2024-01-05 |
| tower-lsp-server | 0.23.0 (2025-12-07); 0.24.0-rc.1 (2026-09-11) | MIT OR Apache-2.0 | async (fork of tower-lsp) | 0.23: `ls-types ^0.0`; 0.24-rc: `gen-lsp-types ^0.11` | last commit 2026-09-11 |
| lsp-server | 0.10.0 (2026-07-16) | MIT OR Apache-2.0 | sync, crossbeam channels, you own the loop | none (raw `serde_json::Value`) | in rust-analyzer tree, last touched 2026-11-30 |
| async-lsp | 0.2.4 (2026-04-24) | MIT OR Apache-2.0 | async, tower `Layer`s | `lsp-types 0.95.0` (exact pin) | last commit 2026-08-09 |
| lsp-types | 0.97.0 (2024-06-04) | MIT | types only | - | last commit 2024-06-04 |

Sources: crates.io API `https://crates.io/api/v1/crates/{tower-lsp,tower-lsp-server,lsp-server,async-lsp,lsp-types}`
(versions, dates, licenses) and `.../{crate}/{version}/dependencies` (pins); commit dates from
`https://api.github.com/repos/{ebkalderon/tower-lsp,tower-lsp-community/tower-lsp-server,oxalica/async-lsp,gluon-lang/lsp-types}/commits`
and `https://api.github.com/repos/rust-lang/rust-analyzer/commits?path=lib/lsp-server`. async-lsp's exact pin:
https://github.com/oxalica/async-lsp/blob/main/Cargo.toml (line 68-69 comment links lsp-types issue 284).

**tower-lsp** - effectively unmaintained: no release since 0.20.0 and the fork's changelog calls the types crate it
depends on "unmaintained" (https://github.com/tower-lsp-community/tower-lsp-server/blob/main/CHANGELOG.md, 0.23.0 section).
- Concurrency: incoming messages go through `buffer_unordered(max_concurrency)`, default 4
  (https://github.com/ebkalderon/tower-lsp/blob/v0.20.0/src/transport.rs#L22, #L116-L117). A request that arrives while a
  slow one runs is started in parallel; responses are written as they finish, not in arrival order.
- Notifications run through the same concurrent path, so `didChange` can race a later `hover`; open issue
  "Consider ditching concurrent handler execution" (https://github.com/ebkalderon/tower-lsp/issues/284).
- `concurrency_level(1)` forces sequential processing "thereby implicitly disabling support for `$/cancelRequest`"
  (https://github.com/ebkalderon/tower-lsp/blob/v0.20.0/src/transport.rs#L76-L84).
- Cancellation: pending handler futures are wrapped in `future::abortable`; cancel yields a RequestCancelled error
  (https://github.com/ebkalderon/tower-lsp/blob/v0.20.0/src/service/pending.rs#L25-L47).
- Lifecycle is built in: before `initialize` -> ServerNotInitialized; after `shutdown` -> InvalidRequest
  (https://github.com/ebkalderon/tower-lsp/blob/v0.20.0/src/service/layers.rs#L302-L310). Unknown request ->
  MethodNotFound with `data` = method name (https://github.com/ebkalderon/tower-lsp/blob/v0.20.0/src/jsonrpc/router.rs#L86-L96).
- `shutdown` returns `Result<()>`, i.e. `"result": null` (https://github.com/ebkalderon/tower-lsp/blob/v0.20.0/src/lib.rs, `async fn shutdown`).
- Uses `url::Url` for URIs (`pub use url::Url;`, https://github.com/gluon-lang/lsp-types/blob/v0.94.1/src/lib.rs#L26),
  which parses and normalizes on deserialize, so a URI may not echo back byte-for-byte (https://docs.rs/lsp-types/0.94.1/lsp_types/struct.Url.html).

**tower-lsp-server** - the active community fork ("A community fork of tower-lsp",
https://github.com/tower-lsp-community/tower-lsp-server/blob/main/README.md). Same architecture: still
`buffer_unordered(self.max_concurrency)` (https://github.com/tower-lsp-community/tower-lsp-server/blob/main/src/transport.rs#L120),
so the same ordering and cancellation behaviour. Its types crate changed twice in a year: lsp-types 0.97 (0.21.0) ->
`ls-types` fork (0.23.0) -> `gen-lsp-types` (0.24.0-rc.1, breaking) (CHANGELOG above).

**lsp-server + lsp-types** - "A language server scaffold, exposing a synchronous crossbeam-channel based API ... you
control the message dispatch loop yourself" (https://github.com/rust-lang/rust-analyzer/blob/master/lib/lsp-server/src/lib.rs#L1-L3).
No built-in concurrency or cancellation: a slow request blocks the loop unless you spawn work yourself
("You need spawning tasks and managing ongoing requests/responses manually", https://github.com/oxalica/async-lsp/blob/main/README.md).
`Response.response_result` is `Result<serde_json::Value, ResponseError>`, so any JSON (including `{}` or `null`) can be
sent as a result (https://github.com/rust-lang/rust-analyzer/blob/master/lib/lsp-server/src/msg.rs#L82-L99). Request ids are
`i32` or `String` and echo as given (same file, #L43-L46). Helpers `initialize_start` answer pre-initialize requests
with ServerNotInitialized (https://github.com/rust-lang/rust-analyzer/blob/master/lib/lsp-server/src/lib.rs#L160-L176) and
`handle_shutdown` replies `()` = `null` and then demands `exit` within 30 s (same file, #L347-L373); both differ from lsp4j,
so do not use them. `Request`/`Notification.params` are skipped when null (msg.rs #L76-L78, #L159-L161).

**async-lsp** - tower-layer based; requests run concurrently, notifications run synchronously in order
(https://github.com/oxalica/async-lsp/blob/main/README.md "Overview" and "Similar projects"). Optional `ConcurrencyLayer`
provides max-concurrency and `$/cancelRequest` (https://github.com/oxalica/async-lsp/blob/main/src/concurrency.rs#L1-L8);
`LifecycleLayer` errors requests during init/shutdown (https://github.com/oxalica/async-lsp/blob/main/src/server.rs#L1-L10).
Default router: unknown request -> MethodNotFound "No such method X"; unknown non-`$/` notification **breaks the main loop**
(https://github.com/oxalica/async-lsp/blob/main/src/router.rs#L56-L73). Pinned to lsp-types 0.95.

## 2. What the Java server does on the wire

**Transport/threading.** `Launcher.createLauncher(server, LanguageClient.class, in, out)` (GroovyLanguageServer.java#L56)
builds a plain jsonrpc launcher with validation off (`JRPC/Launcher.java#L55-L62`, builder field `validateMessages` default false,
#L235). One thread from `Executors.newCachedThreadPool()` (#L327) runs `ConcurrentMessageProcessor`, which "listens for new
messages in a dedicated thread" and hands each to the consumer on that thread (`JRPC/json/ConcurrentMessageProcessor.java#L28`,
#L110-L113). Every GroovyServices handler compiles synchronously and returns `CompletableFuture.completedFuture(...)`
(e.g. providers/HoverProvider.java#L93), so messages are processed strictly one at a time in arrival order and each response
is written before the next message is read. `$/cancelRequest` is handled by `RemoteEndpoint.handleCancellation`
(`JRPC/RemoteEndpoint.java#L233-L255`) but futures are already complete, so it never changes output. `System.out` is
redirected to stderr so only LSP goes to stdout (GroovyLanguageServer.java#L50-L54). Outgoing header is only
`Content-Length` for UTF-8 (`JRPC/json/StreamMessageConsumer.java#L80-L89`).

**initialize** (GroovyLanguageServer.java#L72-L98): sets workspace root from `rootUri` only (then builds the compilation unit),
and returns exactly (null fields omitted, see below):
```json
{"capabilities":{"textDocumentSync":1,"hoverProvider":true,
 "completionProvider":{"resolveProvider":false,"triggerCharacters":["."]},
 "signatureHelpProvider":{"triggerCharacters":["(",","]},"definitionProvider":true,
 "typeDefinitionProvider":true,"referencesProvider":true,"documentSymbolProvider":true,
 "workspaceSymbolProvider":true,"renameProvider":true}}
```
No `serverInfo` (`L4J/org.eclipse.lsp4j/src/main/java/org/eclipse/lsp4j/Protocol.xtend#L4193-L4206`); enums serialize as
their numeric value (`JRPC/json/adapters/EnumTypeAdapter.java#L100`).

**Requests handled** (GroovyServices.java): `textDocument/hover` (#L214), `completion` (#L223), `definition` (#L278),
`signatureHelp` (#L288), `typeDefinition` (#L333), `references` (#L343), `documentSymbol` (#L352), `workspace/symbol`
(#L362), `rename` (#L368), plus `initialize`, `shutdown` (GroovyLanguageServer.java#L100-L103).
**Notifications handled**: `didOpen`, `didChange`, `didClose` (each recompiles and publishes diagnostics, GroovyServices.java#L140-L159),
`didSave` (no-op, #L161-L164), `workspace/didChangeWatchedFiles` (#L166-L177), `workspace/didChangeConfiguration`
(reads `settings.groovy.classpath`, #L179-L209), `initialized` (lsp4j default no-op, `L4J/org.eclipse.lsp4j/src/main/java/org/eclipse/lsp4j/services/LanguageServer.java#L53-L61`), `exit`.
**Server -> client**: only `textDocument/publishDiagnostics` (GroovyServices.java#L478-L479).

**Result shapes as lsp4j 0.12 serializes them.**
- Gson is built without `serializeNulls` (`JRPC/json/MessageJsonHandler.java#L78-L86`), so every null *field* is omitted.
  But the envelope always writes `"result"`, using `writeNullValue` when null, and writes `"params": null` explicitly
  (`JRPC/json/adapters/MessageTypeAdapter.java#L393-L437`, #L452-L457). So a null hover is `"result":null`, never missing.
- `shutdown` returns `new Object()` (GroovyLanguageServer.java#L102) -> `"result":{}` (not `null` as the spec says, SPEC#shutdown-request-leftwards_arrow_with_hook).
- `exit` calls `System.exit(0)` unconditionally, no response (GroovyLanguageServer.java#L106-L108); spec wants 1 if no prior shutdown (SPEC#exit-notification-arrow_right).
- completion: `Either.forLeft(items)` (plain array) normally, `Either.forRight(new CompletionList(true, items))` -> `{"isIncomplete":true,"items":[...]}` only when incomplete; empty -> `[]` (providers/CompletionProvider.java#L84-L121). Documentation is `MarkupContent` markdown (#L186).
- hover: `MarkupContent{kind:"markdown", value:"```groovy\n...\n```"}` with optional `\n\n---\n\n` doc, no `range`; or `null` (providers/HoverProvider.java#L53-L93). lsp4j's field is `Either<List<Either<String,MarkedString>>, MarkupContent>` (Protocol.xtend#L3698).
- definition/typeDefinition: always the `Location[]` arm, `[]` when nothing found (providers/DefinitionProvider.java#L50-L73).
- documentSymbol: `List<Either<SymbolInformation,DocumentSymbol>>`, always `forLeft` -> flat `SymbolInformation[]` (providers/DocumentSymbolProvider.java#L70-L84).
- workspace/symbol: `SymbolInformation[]` (providers/WorkspaceSymbolProvider.java#L50-L95).
- signatureHelp: empty case is `{"signatures":[],"activeSignature":-1,"activeParameter":-1}` (providers/SignatureHelpProvider.java#L63-L88); fields are `Integer` (Protocol.xtend#L5390, #L5401).
- rename: `WorkspaceEdit(documentChanges)` only - `changes` omitted; `TextDocumentEdit` with `VersionedTextDocumentIdentifier(uri, null)` so `version` is **omitted** (providers/RenameProvider.java#L69-L71, #L146-L148; `Integer version`, Protocol.xtend#L6046). Possible `RenameFile` entries (#L116-L119).
- Diagnostics: only `range`, `severity` (1 fatal / 2 otherwise), `message`; URI from `Paths.get(...).toUri()`; files that had diagnostics before get `[]` (GroovyServices.java#L482-L520).

**Unknown / unimplemented methods.**
- Unknown request -> error `-32601` "Unsupported request method: X", no data; unknown `$/` request -> `"result":null`
  (`JRPC/services/GenericEndpoint.java#L134-L144`). Spec wants MethodNotFound for `$/` requests (SPEC, "$ Notifications and Requests").
- Unknown notification -> logged only (#L165-L177).
- Methods declared on lsp4j interfaces but not overridden (e.g. `textDocument/codeAction`, `completionItem/resolve`,
  `workspace/executeCommand`) throw `UnsupportedOperationException` (`L4J/org.eclipse.lsp4j/src/main/java/org/eclipse/lsp4j/services/TextDocumentService.java#L112-L122`,
  `.../WorkspaceService.java#L43-L44`), which lsp4j turns into `-32603` "Internal error." with the Java stack trace as `data`
  (`JRPC/RemoteEndpoint.java#L50-L72`, #L257-L300). Same for any runtime exception in a handler.
- No lifecycle gate: requests before `initialize` or after `shutdown` are processed normally (nothing in GroovyLanguageServer.java checks state; contrast SPEC#initialize-request-leftwards_arrow_with_hook).
- Numeric ids are read with `nextInt()` (`JRPC/json/adapters/MessageTypeAdapter.java#L107-L111`) and written back as given (#L440-L447).

## 3. Position encoding

- LSP default is UTF-16 code units; 3.17 adds negotiable `positionEncoding` (SPEC#position, SPEC "New in 3.17 ... Prior to
  3.17 the offsets were always based on a UTF-16 string representation"; `ServerCapabilities.positionEncoding`).
- lsp4j 0.12 predates this: `Protocol.xtend` has no `positionEncoding` field at all (grep of L4J/.../Protocol.xtend), so the
  Java server never advertises one and clients must assume UTF-16.
- Java `String` indices are UTF-16 code units; `Positions.getOffset` adds `character` directly to a `char` index and only
  counts `\n` as a line break (`src/main/java/net/prominic/lsp/utils/Positions.java#L39-L70`); Groovy AST columns are
  converted by subtracting 1 (util/GroovyLanguageServerUtils.java#L51-L59). Note `(char) reader.read() == -1` can never be
  true (`char` is unsigned), so a `line` past EOF loops forever in Java (Positions.java#L46-L49).
- lsp-types: `Position { line: u32, character: u32 }`, "meaning of this offset is determined by the negotiated
  `PositionEncodingKind`" (https://github.com/gluon-lang/lsp-types/blob/v0.97.0/src/lib.rs#L235-L249); it offers the
  `PositionEncodingKind::{UTF8,UTF16,UTF32}` constants (#L312-L322) and capability fields (#L1560, #L1809) but **no
  conversion code**. Rust `&str` is UTF-8, so the port must convert with `char::len_utf16`
  (https://doc.rust-lang.org/std/primitive.char.html#method.len_utf16) and must not advertise `positionEncoding`.

## 4. Recommendation and traps

**Recommendation: `lsp-server` 0.10 for transport + `lsp-types` 0.97 for *parsing params* + hand-written serde structs
(or `serde_json::json!`) for results that must match lsp4j.** Reasons: the Java server is single-threaded and in-order
(section 2), which lsp-server's own loop reproduces exactly; tower-lsp(-server) reorders by default and cannot return
`{}` for shutdown or `-1` in `activeSignature`; async-lsp kills the loop on unknown notifications by default and pins an
older lsp-types; lsp-server has no lifecycle policy of its own if you skip `initialize_start`/`handle_shutdown`, and its
`Value` results let us emit lsp4j's exact shapes. Use `ls-types`/`gen-lsp-types` only if lsp-types' stagnation bites.

**Traps that make recorded sessions differ (null vs missing matters, key order does not):**
1. `shutdown` must answer `{}` (section 2), not `null`; `exit` must exit 0 even without shutdown.
2. Envelope: always emit `"result"` (null when no value); omit null fields inside results (lsp4j Gson). serde: put
   `skip_serializing_if = "Option::is_none"` everywhere - lsp-types does this mostly, but
   `OptionalVersionedTextDocumentIdentifier.version: Option<i32>` has no skip and would print `"version":null` where Java
   omits it (https://github.com/gluon-lang/lsp-types/blob/v0.97.0/src/lib.rs#L868-L882).
3. `SignatureHelp.active_signature/active_parameter` are `Option<u32>` in lsp-types
   (https://github.com/gluon-lang/lsp-types/blob/v0.97.0/src/signature_help.rs#L147-L153): cannot carry Java's `-1`.
4. Untagged enums: `CompletionResponse::{Array,List}` (completion.rs#L345-L348), `DocumentSymbolResponse::{Flat,Nested}`
   (document_symbols.rs#L40-L43), `GotoDefinitionResponse::{Scalar,Array,Link}` (lib.rs#L2506-L2510) - pick `Array`, `List`
   only when incomplete, `Flat`, and `Array` (never `Scalar`) to match Java.
5. Hover must use `HoverContents::Markup` (hover.rs#L82-L86) with no `range`.
6. Unknown request text/data: lsp4j says "Unsupported request method: X" with no `data`; tower-lsp adds `data`
   (router.rs above). Unimplemented-but-declared methods return -32603 with a Java stack trace in `data` - recordings
   should normalize `error.data`, or the port should match code+message only.
7. `$/` requests return `null` in Java; `$/` notifications and unknown notifications are silently dropped.
8. Requests before `initialize`/after `shutdown` must still be served (no -32002 / -32600).
9. Diagnostics are built in a `HashMap`/`HashSet` (GroovyServices.java#L483, #L506-L508), so the order of several
   `publishDiagnostics` for different files is unspecified - compare them as a set per message batch.
10. completion and signatureHelp may temporarily edit the document and call `didChange` twice
    (GroovyServices.java#L232-L271, #L297-L328), and each `didChange` compiles and publishes diagnostics - so these
    requests can emit extra `publishDiagnostics` notifications **before** their response.
11. URIs: lsp4j passes strings through; `url::Url` (tower-lsp) normalizes. Diagnostic URIs come from `Path.toUri()`
    (`file:///...`), not from the client's spelling (GroovyServices.java#L501).
12. Ids: Java reads numeric ids as `int` (MessageTypeAdapter.java#L107-L111); lsp-server uses `i32` (msg.rs#L43-L46) - same range.

**Front door forwarding to the Java child.** Spawn the jar as a child with piped stdin/stdout (stderr inherited). Run one
reader per side doing Content-Length framing (lsp-server's `read_msg_text`/`write_msg_text` show the framing,
https://github.com/rust-lang/rust-analyzer/blob/master/lib/lsp-server/src/msg.rs#L280-L300), but keep each body as raw
bytes or `serde_json::value::RawValue` rather than re-serializing through `lsp_server::Message` (which drops
`"params":null`, msg.rs#L76-L78). Routing:
- Client request the Rust side does not own -> write the original bytes to the child unchanged; the child replies with the
  same `id` (lsp4j echoes it, MessageTypeAdapter.java#L440-L447), and the front door copies that response to stdout unchanged.
  Since all forwarded ids are the client's own, no id remapping is needed.
- Every notification that changes state (`didOpen/didChange/didClose/didChangeConfiguration/didChangeWatchedFiles`)
  must be teed to both the child and the Rust core so both see the same documents; suppress one side's resulting
  `publishDiagnostics` (prefer the owner of diagnostics) to avoid duplicates.
- Child -> client messages that are not responses to a forwarded request (here only `textDocument/publishDiagnostics`)
  are copied through verbatim. If the child ever sends a request, forward it and route the client's response back by id.
- If the front door must issue its own requests to the child (warm-up, `shutdown`), use a disjoint id space (e.g.
  string ids `"fd-1"`; lsp4j accepts string ids, MessageTypeAdapter.java#L107-L111) and swallow those responses.
- Keep one writer to stdout, and to keep Java's ordering, forward one request at a time and wait for its response (the
  child is serial anyway, section 2). On `shutdown`, forward it and return the child's `{}`; on `exit`, forward, wait
  for the child to exit, then exit 0.
