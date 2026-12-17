//! Every answer of a ported method in the recorded sessions (rust/app-cases/lsp/sessions,
//! recorded from the Java server on JDK 21) must come out of `Services` fed the same client
//! messages: unit 6's symbols (in any order, ADR-003), unit 7's definition and type definition.
//! Where `Services` leaves the answer to Java (`None`), the request is listed in `FALLBACK`.
//! `GROOVYLS_SHOW=<part of a session name>` prints the answers compared.

use std::fs;
use std::path::{Path, PathBuf};

use groovyls_workspace::Services;
use serde_json::{Value, json};

const JDK: &str = "/usr/lib/jvm/temurin-21-jdk";

/// Requests answered by Java on purpose (session, request ids), with why.
const FALLBACK: &[(&str, std::ops::RangeInclusive<i64>, &str)] = &[
    (
        "Manual.definition.members",
        246..=247,
        "`q.foo()`: q's type comes from its default value, which the index does not hold",
    ),
    (
        "Manual.definition.every_position",
        1784..=1789,
        "`q.foo()`: q's type comes from its default value, which the index does not hold",
    ),
];

fn read_jsonl(p: &Path) -> Vec<Value> {
    fs::read_to_string(p)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn is_notification(method: &str) -> bool {
    method.starts_with("textDocument/did")
        || method.starts_with("workspace/didChange")
        || method == "initialized"
        || method == "exit"
        || method == "$/cancelRequest"
}

/// lsp-replay's `wrap`.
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
    out
}

fn copy_dir(from: &Path, to: &Path) {
    for e in fs::read_dir(from).into_iter().flatten().flatten() {
        let dest = to.join(e.file_name());
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = fs::create_dir_all(&dest);
            copy_dir(&e.path(), &dest);
        } else {
            let _ = fs::copy(e.path(), &dest);
        }
    }
}

fn sorted(mut v: Value) -> Value {
    if let Value::Array(a) = &mut v {
        a.sort_by_cached_key(Value::to_string);
    }
    v
}

#[test]
fn symbols_match_the_recorded_sessions() -> Result<(), String> {
    compare(
        &["textDocument/documentSymbol", "workspace/symbol"],
        "symbol",
    )
}

#[test]
fn definitions_match_the_recorded_sessions() -> Result<(), String> {
    compare(
        &["textDocument/definition", "textDocument/typeDefinition"],
        "definition",
    )
}

fn compare(methods: &[&str], what: &str) -> Result<(), String> {
    if !Path::new(JDK).exists() {
        eprintln!("skipped: the oracle's JDK ({JDK}) is not installed");
        return Ok(());
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../app-cases/lsp/sessions");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".client.jsonl")
                .map(str::to_owned)
        })
        .collect();
    names.sort();
    let jdk = groovyls_classpath::jdk::find_jdk(Some(Path::new(JDK))).map(|(j, _)| j);
    let mut failures = Vec::new();
    let mut compared = 0;
    let mut left = 0;
    for (n, name) in names.iter().enumerate() {
        let client = read_jsonl(&dir.join(format!("{name}.client.jsonl")));
        let messages = wrap(&client);
        let symbol_ids: Vec<i64> = messages
            .iter()
            .filter(|m| m["method"].as_str().is_some_and(|x| methods.contains(&x)))
            .filter_map(|m| m["id"].as_i64())
            .collect();
        if symbol_ids.is_empty() {
            continue;
        }
        let ws: PathBuf =
            std::env::temp_dir().join(format!("groovyls-ws-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&ws);
        fs::create_dir_all(ws.join("src/main/groovy")).map_err(|e| e.to_string())?;
        let files = dir.join(format!("{name}.files"));
        if files.is_dir() {
            copy_dir(&files, &ws);
        }
        let root_path = ws.to_string_lossy().into_owned();
        let root_uri = format!("file://{root_path}");
        let mut services = Services::new(jdk.clone());
        let mut answers = Vec::new();
        for m in &messages {
            let m: Value = serde_json::from_str(
                &m.to_string()
                    .replace("{rootpath}", &root_path)
                    .replace("{root}", &root_uri),
            )
            .map_err(|e| e.to_string())?;
            let answer = services.handle(&m);
            if let Some(id) = m["id"].as_i64()
                && symbol_ids.contains(&id)
            {
                answers.push((id, answer));
            }
        }
        let _ = fs::remove_dir_all(&ws);
        let server = read_jsonl(&dir.join(format!("{name}.server.jsonl")));
        for (id, answer) in answers {
            let fallback = FALLBACK
                .iter()
                .any(|(f, ids, _)| *f == name && ids.contains(&id));
            compared += 1;
            let expected = server
                .iter()
                .find(|s| s["id"] == json!(id) && s.get("method").is_none())
                .map(|s| s["result"].clone())
                .unwrap_or(Value::Null);
            let Some(mine) = answer else {
                if fallback {
                    left += 1;
                } else {
                    failures.push(format!("{name} #{id}: left to Java"));
                }
                continue;
            };
            if fallback {
                failures.push(format!("{name} #{id}: answered, remove it from FALLBACK"));
            }
            let mine: Value = serde_json::from_str(
                &mine
                    .to_string()
                    .replace(&root_uri, "{root}")
                    .replace(&root_path, "{rootpath}"),
            )
            .map_err(|e| e.to_string())?;
            if std::env::var("GROOVYLS_SHOW").is_ok_and(|v| name.contains(&v)) {
                eprintln!("{name} #{id}: {mine}");
            }
            if sorted(mine.clone()) != sorted(expected.clone()) {
                failures.push(format!("{name} #{id}:\n  java {expected}\n  rust {mine}"));
            }
        }
    }
    if failures.is_empty() {
        eprintln!(
            "{} {what} answers match, {left} left to Java",
            compared - left
        );
        Ok(())
    } else {
        Err(format!(
            "{} of {compared} differ:\n{}",
            failures.len(),
            failures.join("\n")
        ))
    }
}
