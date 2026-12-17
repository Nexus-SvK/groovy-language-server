//! Front door of the Rust Groovy language server (ADR-001).
//!
//! It owns stdio from the start. Every client message is forwarded, byte for byte, to the
//! original Java server running as a child process, and everything the child sends is passed
//! back to the client. Every client message also goes to the Rust mirror of the server's state
//! (`groovyls-workspace`). For the methods a ported unit claims in [`route`], the mirror's answer
//! replaces Java's response when that arrives (ADR-019): Java still sees the request, so its
//! state and the notifications it sends stay as they were, in the same order. The lift removes
//! the child.
//!
//! Environment:
//! - `GROOVYLS_FALLBACK_CMD`: command line that starts the Java server (split on whitespace).
//!   Default: `$JAVA_HOME/bin/java` (or `java`) `-jar <dir of this binary>/groovy-language-server-all.jar`.
//! - `RUST_ANYTHING_FALLBACK_JOURNAL`: file that gets one line per message sent to the Java server.
//! - `RUST_ANYTHING_UNIT_<NAME>=original`: send that unit's methods back to the Java server
//!   (`SYMBOLS`: unit 6, document and workspace symbols).

mod frame;

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use groovyls_workspace::Services;
use serde_json::{Value, json};

const FALLBACK_JAR: &str = "groovy-language-server-all.jar";

/// Who answers a client message.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    /// The original Java server.
    Java,
    /// A ported unit, by its kill-switch name.
    Rust(&'static str),
}

/// The methods each ported unit answers, with the unit's kill-switch name.
const UNITS: &[(&str, &[&str])] = &[
    (
        "SYMBOLS",
        &["textDocument/documentSymbol", "workspace/symbol"],
    ),
    (
        "DEFINITION",
        &["textDocument/definition", "textDocument/typeDefinition"],
    ),
    ("HOVER", &["textDocument/hover"]),
    (
        "REFERENCES",
        &["textDocument/references", "textDocument/rename"],
    ),
    ("SIGNATURE", &["textDocument/signatureHelp"]),
    ("COMPLETION", &["textDocument/completion"]),
];

fn unit_enabled(name: &str) -> bool {
    std::env::var(format!("RUST_ANYTHING_UNIT_{name}")).map_or(true, |v| v != "original")
}

/// Picks who answers a message: a ported unit's method (unless its kill switch sends it back),
/// or Java.
fn route(message: &Value) -> Route {
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        return Route::Java;
    };
    if message.get("id").is_none() {
        return Route::Java;
    }
    UNITS
        .iter()
        .find(|(name, methods)| methods.contains(&method) && unit_enabled(name))
        .map_or(Route::Java, |(name, _)| Route::Rust(name))
}

/// Rust answers waiting for Java's response to the same request id.
type Replacements = Arc<Mutex<HashMap<String, Value>>>;

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("groovy-language-server: {e}");
            ExitCode::FAILURE
        }
    }
}

fn fallback_command() -> Result<Vec<String>, String> {
    if let Ok(cmd) = std::env::var("GROOVYLS_FALLBACK_CMD") {
        let parts: Vec<String> = cmd.split_whitespace().map(str::to_owned).collect();
        if parts.is_empty() {
            return Err("GROOVYLS_FALLBACK_CMD is empty".into());
        }
        return Ok(parts);
    }
    let java = std::env::var_os("JAVA_HOME")
        .map(|home| PathBuf::from(home).join("bin").join("java"))
        .unwrap_or_else(|| PathBuf::from("java"));
    let exe = std::env::current_exe().map_err(|e| format!("cannot find this binary: {e}"))?;
    let jar = exe
        .parent()
        .map(|d| d.join(FALLBACK_JAR))
        .ok_or("binary has no parent folder")?;
    Ok(vec![
        java.to_string_lossy().into_owned(),
        "-jar".into(),
        jar.to_string_lossy().into_owned(),
    ])
}

/// The JDK the mirror reads classes from: the one the Java server runs on.
fn mirror_jdk(cmd: &[String]) -> Option<groovyls_classpath::Jdk> {
    let java = Path::new(cmd.first()?);
    let home = java
        .parent()
        .filter(|bin| bin.file_name().is_some_and(|n| n == "bin"))
        .and_then(Path::parent);
    groovyls_classpath::jdk::find_jdk(home).map(|(j, _)| j)
}

fn spawn_java() -> Result<Child, String> {
    let cmd = fallback_command()?;
    Command::new(&cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("cannot start the Java server ({}): {e}", cmd.join(" ")))
}

fn run() -> Result<ExitCode, String> {
    let mut child = spawn_java()?;
    let child_in = child.stdin.take().ok_or("Java server has no stdin")?;
    let child_out = child.stdout.take().ok_or("Java server has no stdout")?;

    // One writer to the client: Java's frames, with Rust answers in place of the responses to
    // the requests a ported unit answers.
    let replacements: Replacements = Arc::new(Mutex::new(HashMap::new()));
    let waiting = Arc::clone(&replacements);
    let pump = thread::spawn(move || -> io::Result<()> {
        let mut r = BufReader::new(child_out);
        let mut out = io::stdout();
        while let Some(f) = frame::read(&mut r)? {
            let replaced = replacement(&f.body, &waiting)?;
            match replaced {
                Some(bytes) => out.write_all(&bytes)?,
                None => out.write_all(&f.raw)?,
            }
            out.flush()?;
        }
        Ok(())
    });

    let jdk = fallback_command().ok().and_then(|c| mirror_jdk(&c));
    let forwarded = forward_client(child_in, &replacements, jdk);
    // The client closed stdin or sent `exit`: Java exits on its own after `exit`; wait for it so
    // its last messages reach the client, and exit with its status.
    let status = child.wait().map_err(|e| e.to_string())?;
    let pumped = pump
        .join()
        .map_err(|_| "output thread panicked".to_owned())?;
    forwarded?;
    pumped.map_err(|e| format!("writing to the client failed: {e}"))?;
    Ok(ExitCode::from(
        status
            .code()
            .and_then(|c| u8::try_from(c).ok())
            .unwrap_or(1),
    ))
}

/// The framed Rust answer for a Java response whose request a ported unit answered.
fn replacement(body: &[u8], waiting: &Replacements) -> io::Result<Option<Vec<u8>>> {
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return Ok(None);
    };
    let Some(id) = message
        .get("id")
        .filter(|_| message.get("method").is_none())
    else {
        return Ok(None);
    };
    let answer = waiting
        .lock()
        .map_err(|_| io::Error::other("replacements lock poisoned"))?
        .remove(&id.to_string());
    Ok(answer.map(|result| {
        let body = json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string();
        let mut bytes = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        bytes.extend_from_slice(body.as_bytes());
        bytes
    }))
}

fn forward_client(
    mut child_in: ChildStdin,
    replacements: &Replacements,
    jdk: Option<groovyls_classpath::Jdk>,
) -> Result<(), String> {
    // The mirror runs while any unit is on.
    let mut mirror = UNITS
        .iter()
        .any(|(name, _)| unit_enabled(name))
        .then(|| Services::new(jdk));
    let mut journal = match std::env::var_os("RUST_ANYTHING_FALLBACK_JOURNAL") {
        Some(path) => Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|e| format!("cannot open fallback journal: {e}"))?,
        ),
        None => None,
    };
    let mut stdin = BufReader::new(io::stdin().lock());
    while let Some(f) =
        frame::read(&mut stdin).map_err(|e| format!("reading from the client failed: {e}"))?
    {
        let message: Value = serde_json::from_slice(&f.body).unwrap_or(Value::Null);
        let answer = mirror.as_mut().and_then(|m| m.handle(&message));
        let mut route = route(&message);
        if let (Route::Rust(_), Some(result), Some(id)) = (&route, answer, message.get("id")) {
            replacements
                .lock()
                .map_err(|_| "replacements lock poisoned".to_owned())?
                .insert(id.to_string(), result);
        } else {
            // the mirror leaves this one to Java (Java throws there)
            route = Route::Java;
        }
        match route {
            Route::Rust(_) => {
                // Java still gets the request: its state and notifications stay as recorded
                if child_in
                    .write_all(&f.raw)
                    .and_then(|()| child_in.flush())
                    .is_err()
                {
                    return Ok(());
                }
            }
            Route::Java => {
                if let Some(j) = journal.as_mut() {
                    let method = message
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or("(response)");
                    writeln!(j, "{method}").map_err(|e| e.to_string())?;
                }
                if child_in
                    .write_all(&f.raw)
                    .and_then(|()| child_in.flush())
                    .is_err()
                {
                    // Java already exited (after `exit`); nothing more to forward.
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ported_methods_go_to_rust_and_the_rest_to_java() {
        for m in [
            json!({"id": 1, "method": "initialize"}),
            json!({"method": "textDocument/didOpen"}),
            json!({"id": 2, "method": "textDocument/formatting"}),
            json!({"id": 3, "result": null}),
        ] {
            assert_eq!(route(&m), Route::Java);
        }
        assert_eq!(
            route(&json!({"id": 4, "method": "workspace/symbol"})),
            Route::Rust("SYMBOLS")
        );
        assert_eq!(
            route(&json!({"id": 5, "method": "textDocument/typeDefinition"})),
            Route::Rust("DEFINITION")
        );
        assert_eq!(
            route(&json!({"id": 6, "method": "textDocument/hover"})),
            Route::Rust("HOVER")
        );
        assert_eq!(
            route(&json!({"id": 7, "method": "textDocument/rename"})),
            Route::Rust("REFERENCES")
        );
        assert_eq!(
            route(&json!({"id": 8, "method": "textDocument/signatureHelp"})),
            Route::Rust("SIGNATURE")
        );
        assert_eq!(
            route(&json!({"id": 9, "method": "textDocument/completion"})),
            Route::Rust("COMPLETION")
        );
    }
}
