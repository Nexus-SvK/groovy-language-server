//! Front door of the Rust Groovy language server (ADR-001).
//!
//! It owns stdio from the start. Every client message goes to a router; whatever no Rust unit
//! answers yet is forwarded, byte for byte, to the original Java server running as a child
//! process, and everything the child sends is passed back to the client unchanged. Units move to
//! Rust one at a time by claiming methods in [`route`]; the lift removes the child.
//!
//! Environment:
//! - `GROOVYLS_FALLBACK_CMD`: command line that starts the Java server (split on whitespace).
//!   Default: `$JAVA_HOME/bin/java` (or `java`) `-jar <dir of this binary>/groovy-language-server-all.jar`.
//! - `RUST_ANYTHING_FALLBACK_JOURNAL`: file that gets one line per message sent to the Java server.
//! - `RUST_ANYTHING_UNIT_<NAME>=original`: send that unit's methods back to the Java server.

mod frame;

use std::fs::OpenOptions;
use std::io::{self, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::Value;

const FALLBACK_JAR: &str = "groovy-language-server-all.jar";

/// Who answers a client message.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    /// The original Java server.
    Java,
}

/// Picks who answers a message. No unit is ported yet, so everything goes to Java; a ported unit
/// adds its methods here, guarded by its `RUST_ANYTHING_UNIT_<NAME>` kill switch.
fn route(_message: &Value) -> Route {
    Route::Java
}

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

    // One writer to the client: frames from Java and, later, from Rust units never interleave.
    let client_out = Arc::new(Mutex::new(io::stdout()));
    let to_client = Arc::clone(&client_out);
    let pump = thread::spawn(move || -> io::Result<()> {
        let mut r = BufReader::new(child_out);
        while let Some(f) = frame::read(&mut r)? {
            let mut out = to_client
                .lock()
                .map_err(|_| io::Error::other("stdout lock poisoned"))?;
            out.write_all(&f.raw)?;
            out.flush()?;
        }
        Ok(())
    });

    let forwarded = forward_client(child_in);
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

fn forward_client(mut child_in: ChildStdin) -> Result<(), String> {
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
        match route(&message) {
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
    fn everything_falls_back_to_java_until_a_unit_is_ported() {
        for m in [
            json!({"id": 1, "method": "initialize"}),
            json!({"method": "textDocument/didOpen"}),
            json!({"id": 2, "method": "textDocument/hover"}),
            json!({"id": 3, "result": null}),
        ] {
            assert_eq!(route(&m), Route::Java);
        }
    }
}
