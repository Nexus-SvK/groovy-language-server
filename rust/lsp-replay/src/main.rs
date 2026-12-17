//! Records LSP sessions against a server over stdio and replays them against another.
//!
//! A session is `<name>.client.jsonl` in the sessions folder: one `{"method", "params"}` per line,
//! with `{root}` standing for the workspace folder's URI. `record` wraps it in
//! initialize/initialized ... shutdown/exit, runs the server in a fresh temporary workspace and
//! writes everything the server sent to `<name>.server.jsonl`. `replay` does the same against
//! another server and compares the two after normalizing them per ADR-003. `{rootpath}` stands for
//! the workspace folder as a plain path, and a `<name>.files/` folder next to the session is copied
//! into the workspace before the server starts.
//!
//! Usage:
//!   lsp-replay record <sessions-dir> [--case <name>] -- <server command...>
//!   lsp-replay replay <sessions-dir> [--case <name>] -- <server command...>

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

const TIMEOUT: Duration = Duration::from_secs(60);

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("lsp-replay: {e}");
            ExitCode::from(2)
        }
    }
}

struct Args {
    mode: String,
    dir: PathBuf,
    case: Option<String>,
    server: Vec<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let usage =
        "usage: lsp-replay record|replay <sessions-dir> [--case <name>] -- <server command...>";
    let mode = it.next().ok_or(usage)?;
    if mode != "record" && mode != "replay" {
        return Err(usage.into());
    }
    let dir = PathBuf::from(it.next().ok_or(usage)?);
    let mut case = None;
    let mut server = Vec::new();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--case" => case = Some(it.next().ok_or(usage)?),
            "--" => {
                server.extend(it.by_ref());
            }
            _ => return Err(format!("unexpected argument {a}\n{usage}")),
        }
    }
    if server.is_empty() {
        return Err(usage.into());
    }
    Ok(Args {
        mode,
        dir,
        case,
        server,
    })
}

fn run() -> Result<bool, String> {
    let args = parse_args()?;
    let mut names: Vec<String> = fs::read_dir(&args.dir)
        .map_err(|e| format!("{}: {e}", args.dir.display()))?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".client.jsonl"))
                .map(str::to_owned)
        })
        .filter(|n| args.case.as_deref().is_none_or(|c| c == n))
        .collect();
    names.sort();
    if names.is_empty() {
        return Err("no sessions matched".into());
    }

    let mut failed = Vec::new();
    for name in &names {
        let client = read_jsonl(&args.dir.join(format!("{name}.client.jsonl")))?;
        let files = args.dir.join(format!("{name}.files"));
        let outcome = run_session(&args.server, &client, &files);
        let expected_path = args.dir.join(format!("{name}.server.jsonl"));
        match (args.mode.as_str(), outcome) {
            ("record", Ok(got)) => {
                let text: String = got.iter().map(|m| format!("{m}\n")).collect();
                fs::write(&expected_path, text).map_err(|e| e.to_string())?;
                println!("recorded {name} ({} messages)", got.len());
            }
            ("record", Err(e)) => {
                println!("FAILED  {name}: {e}");
                failed.push(name.clone());
            }
            (_, Err(e)) => {
                println!("FAIL    {name}: {e}");
                failed.push(name.clone());
            }
            (_, Ok(got)) => {
                let expected = read_jsonl(&expected_path)?;
                let methods = request_methods(&client);
                match compare(&normalize(&expected, &methods), &normalize(&got, &methods)) {
                    None => println!("ok      {name}"),
                    Some(diff) => {
                        println!("FAIL    {name}: {diff}");
                        failed.push(name.clone());
                    }
                }
            }
        }
    }
    let passed = names.len() - failed.len();
    println!(
        "\n{passed}/{} sessions {}",
        names.len(),
        if args.mode == "record" {
            "recorded"
        } else {
            "match"
        }
    );
    Ok(failed.is_empty())
}

fn read_jsonl(path: &Path) -> Result<Vec<Value>, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).map_err(|e| format!("{}: {e}", path.display())))
        .collect()
}

/// The full client side of a session: the recorded messages wrapped in the LSP lifecycle, with ids
/// given to requests (anything that is not `textDocument/did*` or a `workspace/didChange*`).
fn wrap(client: &[Value]) -> Vec<Value> {
    let mut out = vec![
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"processId": null, "rootUri": "{root}/", "capabilities": {}}}),
        json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
    ];
    let mut id = 2;
    for m in client {
        let method = m["method"].as_str().unwrap_or_default();
        let mut msg = json!({"jsonrpc": "2.0", "method": method, "params": m["params"]});
        if !is_notification(method) {
            msg["id"] = json!(id);
            id += 1;
        }
        out.push(msg);
    }
    out.push(json!({"jsonrpc": "2.0", "id": id, "method": "shutdown"}));
    out.push(json!({"jsonrpc": "2.0", "method": "exit"}));
    out
}

fn is_notification(method: &str) -> bool {
    method.starts_with("textDocument/did")
        || method.starts_with("workspace/didChange")
        || method == "initialized"
        || method == "exit"
        || method == "$/cancelRequest"
}

/// Request id to method, for the normalizer.
fn request_methods(client: &[Value]) -> Map<String, Value> {
    wrap(client)
        .into_iter()
        .filter_map(|m| Some((m.get("id")?.to_string(), m["method"].clone())))
        .collect()
}

fn frame(v: &Value) -> Vec<u8> {
    let body = v.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

/// Reads framed messages from the server until EOF.
fn spawn_reader(stdout: impl Read + Send + 'static) -> Receiver<Result<Value, String>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        loop {
            let mut len = None;
            loop {
                let mut line = String::new();
                match r.read_line(&mut line) {
                    Ok(0) => return,
                    Ok(_) => {}
                    Err(e) => {
                        let _ = tx.send(Err(e.to_string()));
                        return;
                    }
                }
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                if let Some(v) = line.strip_prefix("Content-Length:") {
                    len = v.trim().parse::<usize>().ok();
                }
            }
            let Some(len) = len else {
                let _ = tx.send(Err("frame without Content-Length".into()));
                return;
            };
            let mut body = vec![0; len];
            if let Err(e) = r.read_exact(&mut body) {
                let _ = tx.send(Err(e.to_string()));
                return;
            }
            let parsed =
                serde_json::from_slice(&body).map_err(|e| format!("bad JSON from server: {e}"));
            if tx.send(parsed).is_err() {
                return;
            }
        }
    });
    rx
}

/// Copies a session's `<name>.files/` folder into the workspace before the server starts.
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    for entry in fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let dest = to.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
            copy_dir(&entry.path(), &dest)?;
        } else {
            fs::copy(entry.path(), &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        }
    }
    Ok(())
}

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("lsp-replay-{}-{nanos}", std::process::id()));
        // The JUnit tests open files under src/main/groovy and the server walks the workspace.
        fs::create_dir_all(dir.join("src/main/groovy")).map_err(|e| e.to_string())?;
        Ok(Self(dir))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_session(server: &[String], client: &[Value], files: &Path) -> Result<Vec<Value>, String> {
    let ws = Workspace::new()?;
    if files.is_dir() {
        copy_dir(files, &ws.0)?;
    }
    let root_path = ws.0.to_str().ok_or("temp path is not UTF-8")?.to_owned();
    let root_uri = format!("file://{root_path}");
    let messages: Vec<Value> = wrap(client)
        .iter()
        .map(|m| {
            let s = m
                .to_string()
                .replace("{rootpath}", &root_path)
                .replace("{root}", &root_uri);
            serde_json::from_str(&s)
        })
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;

    let mut child = Command::new(&server[0])
        .args(&server[1..])
        .current_dir(&ws.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", server[0]))?;
    let result = drive(&mut child, &messages);
    let _ = child.kill();
    let _ = child.wait();
    let got = result?;
    // Put the placeholder back wherever the server echoed the workspace (URIs and plain paths).
    got.into_iter()
        .map(|m| {
            let s = m
                .to_string()
                .replace(&root_uri, "{root}")
                .replace(&root_path, "{rootpath}");
            serde_json::from_str(&s).map_err(|e| e.to_string())
        })
        .collect()
}

/// Sends the messages in order. After each request, waits for its response, so everything the
/// server sends lands between the same two client messages on every run.
fn drive(child: &mut Child, messages: &[Value]) -> Result<Vec<Value>, String> {
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let rx = spawn_reader(child.stdout.take().ok_or("no stdout")?);
    let deadline = Instant::now() + TIMEOUT;
    let mut got = Vec::new();
    for m in messages {
        stdin
            .write_all(&frame(m))
            .map_err(|e| format!("write failed: {e}"))?;
        stdin.flush().map_err(|e| e.to_string())?;
        let Some(id) = m.get("id") else { continue };
        loop {
            let msg = recv(&rx, deadline)?
                .ok_or_else(|| format!("server closed before answering request {id}"))?;
            let done = msg.get("id") == Some(id) && msg.get("method").is_none();
            got.push(msg);
            if done {
                break;
            }
        }
    }
    drop(stdin);
    // After exit: anything else the server sends before closing stdout.
    while let Some(msg) = recv(&rx, deadline)? {
        got.push(msg);
    }
    Ok(got)
}

fn recv(rx: &Receiver<Result<Value, String>>, deadline: Instant) -> Result<Option<Value>, String> {
    let left = deadline.saturating_duration_since(Instant::now());
    match rx.recv_timeout(left) {
        Ok(Ok(v)) => Ok(Some(v)),
        Ok(Err(e)) => Err(e),
        Err(RecvTimeoutError::Disconnected) => Ok(None),
        Err(RecvTimeoutError::Timeout) => Err(format!("timed out after {}s", TIMEOUT.as_secs())),
    }
}

/// ADR-003: lists whose order comes from Java hash maps compare in any order, diagnostics compare
/// by range and severity (not message text), and notifications between two responses compare as a
/// set (publishDiagnostics for several files comes out in hash order). ADR-025: an error response
/// compares by code and message, not `data`.
fn normalize(messages: &[Value], methods: &Map<String, Value>) -> Vec<Value> {
    let mut out = Vec::new();
    let mut pending: Vec<Value> = Vec::new();
    for m in messages {
        if m.get("id").is_some() && m.get("method").is_none() {
            out.append(&mut sorted(std::mem::take(&mut pending)));
            let method = methods
                .get(&m["id"].to_string())
                .and_then(Value::as_str)
                .unwrap_or_default();
            out.push(normalize_response(m.clone(), method));
        } else {
            pending.push(normalize_notification(m.clone()));
        }
    }
    out.append(&mut sorted(pending));
    out
}

fn sorted(mut v: Vec<Value>) -> Vec<Value> {
    v.sort_by_cached_key(Value::to_string);
    v
}

fn sort_array(v: &mut Value) {
    if let Value::Array(a) = v {
        a.sort_by_cached_key(|x| x.to_string());
    }
}

fn normalize_notification(mut m: Value) -> Value {
    if m["method"] == "textDocument/publishDiagnostics"
        && let Some(diags) = m["params"]["diagnostics"].as_array_mut()
    {
        for d in diags.iter_mut() {
            if let Some(o) = d.as_object_mut() {
                o.remove("message");
            }
        }
        sort_array(&mut m["params"]["diagnostics"]);
    }
    m
}

fn normalize_response(mut m: Value, method: &str) -> Value {
    // ADR-025: an error compares by code and message; `data` held Java's stack trace
    if let Some(error) = m.get_mut("error").and_then(Value::as_object_mut) {
        error.remove("data");
    }
    let result = &mut m["result"];
    match method {
        "textDocument/completion" => {
            if result.is_array() {
                sort_array(result);
            } else {
                sort_array(&mut result["items"]);
            }
        }
        "textDocument/references" | "textDocument/documentSymbol" | "workspace/symbol" => {
            sort_array(result)
        }
        "textDocument/rename" => {
            if let Some(changes) = result.get_mut("changes").and_then(Value::as_object_mut) {
                changes.values_mut().for_each(sort_array);
            }
            if let Some(dc) = result
                .get_mut("documentChanges")
                .and_then(Value::as_array_mut)
            {
                for c in dc.iter_mut() {
                    sort_array(&mut c["edits"]);
                }
            }
            sort_array(&mut result["documentChanges"]);
        }
        _ => {}
    }
    m
}

/// The first difference, as a short description, or None when equal.
fn compare(expected: &[Value], got: &[Value]) -> Option<String> {
    for (i, (e, g)) in expected.iter().zip(got).enumerate() {
        if let Some(at) = first_diff(e, g, String::new()) {
            return Some(format!("message {i} differs at {at}"));
        }
    }
    if expected.len() != got.len() {
        return Some(format!(
            "expected {} server messages, got {}",
            expected.len(),
            got.len()
        ));
    }
    None
}

fn first_diff(e: &Value, g: &Value, path: String) -> Option<String> {
    match (e, g) {
        (Value::Object(a), Value::Object(b)) => {
            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            keys.into_iter().find_map(|k| match (a.get(k), b.get(k)) {
                (Some(x), Some(y)) => first_diff(x, y, format!("{path}.{k}")),
                (Some(x), None) => Some(format!("{path}.{k}: missing (expected {})", short(x))),
                (None, Some(y)) => Some(format!("{path}.{k}: unexpected {}", short(y))),
                (None, None) => None,
            })
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => a
            .iter()
            .zip(b)
            .enumerate()
            .find_map(|(i, (x, y))| first_diff(x, y, format!("{path}[{i}]"))),
        _ if e == g => None,
        _ => Some(format!("{path}: expected {}, got {}", short(e), short(g))),
    }
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 120 {
        format!("{}...", s.chars().take(120).collect::<String>())
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_get_ids_and_notifications_do_not() {
        let client = vec![
            json!({"method": "textDocument/didOpen", "params": {}}),
            json!({"method": "textDocument/definition", "params": {}}),
        ];
        let w = wrap(&client);
        assert_eq!(w[2].get("id"), None);
        assert_eq!(w[3]["id"], 2);
        assert_eq!(w[4]["method"], "shutdown");
        assert_eq!(w[4]["id"], 3);
    }

    #[test]
    fn hash_ordered_lists_and_diagnostic_text_are_normalized() {
        let methods: Map<String, Value> = [("2".to_owned(), json!("textDocument/references"))]
            .into_iter()
            .collect();
        let diag = |file: &str, msg: &str| {
            json!({"method": "textDocument/publishDiagnostics",
            "params": {"uri": file, "diagnostics": [{"range": 1, "severity": 2, "message": msg}]}})
        };
        let a = vec![
            diag("a", "x"),
            diag("b", "y"),
            json!({"id": 2, "result": [1, 2]}),
        ];
        let b = vec![
            diag("b", "other"),
            diag("a", "text"),
            json!({"id": 2, "result": [2, 1]}),
        ];
        assert_eq!(
            compare(&normalize(&a, &methods), &normalize(&b, &methods)),
            None
        );
    }

    #[test]
    fn a_real_difference_is_reported_with_its_path() {
        let methods = Map::new();
        let a = vec![json!({"id": 2, "result": {"range": {"start": 1}}})];
        let b = vec![json!({"id": 2, "result": {"range": {"start": 2}}})];
        let diff = compare(&normalize(&a, &methods), &normalize(&b, &methods));
        assert_eq!(
            diff.as_deref(),
            Some("message 0 differs at .result.range.start: expected 1, got 2")
        );
    }

    #[test]
    fn notifications_keep_their_place_between_responses() {
        let methods = Map::new();
        let n = json!({"method": "window/logMessage", "params": {}});
        let r = json!({"id": 2, "result": null});
        assert!(
            compare(
                &normalize(&[n.clone(), r.clone()], &methods),
                &normalize(&[r, n], &methods)
            )
            .is_some()
        );
    }
}
