//! The whole server against every recorded session (rust/app-cases/lsp/sessions), with
//! `lsp-replay` (ADR-002, ADR-003, ADR-025): every response and notification must match what the
//! Java server sent. Needs the JDK the sessions were recorded on (ADR-014).

use std::path::Path;
use std::process::Command;

const JDK: &str = "/usr/lib/jvm/temurin-21-jdk";

#[test]
fn every_recorded_session_replays() -> Result<(), String> {
    if !Path::new(JDK).exists() {
        eprintln!("skipped: the sessions' JDK ({JDK}) is not installed");
        return Ok(());
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cargo = env!("CARGO");
    // the server built in release: the sessions hold thousands of requests
    let built = Command::new(cargo)
        .args(["build", "--release", "--quiet", "--manifest-path"])
        .arg(here.join("Cargo.toml"))
        .status()
        .map_err(|e| e.to_string())?;
    if !built.success() {
        return Err("building the server failed".into());
    }
    // the workspace's target folder (rust/target)
    let server = here.join("../target/release/groovy-language-server");
    let out = Command::new(cargo)
        .args(["run", "--release", "--quiet", "--manifest-path"])
        .arg(here.join("../lsp-replay/Cargo.toml"))
        .args(["--", "replay"])
        .arg(here.join("../app-cases/lsp/sessions"))
        .arg("--")
        .arg(&server)
        .env("JAVA_HOME", JDK)
        .output()
        .map_err(|e| e.to_string())?;
    let report = String::from_utf8_lossy(&out.stdout);
    let summary = report
        .lines()
        .find(|l| l.contains("sessions match"))
        .unwrap_or_default()
        .to_owned();
    let (matched, total) = summary
        .split_whitespace()
        .next()
        .and_then(|n| n.split_once('/'))
        .ok_or(format!("no summary from lsp-replay:\n{report}"))?;
    if matched != total {
        let failed: Vec<&str> = report.lines().filter(|l| l.starts_with("FAIL")).collect();
        return Err(format!("{summary}\n{}", failed.join("\n")));
    }
    eprintln!("{summary}");
    Ok(())
}
