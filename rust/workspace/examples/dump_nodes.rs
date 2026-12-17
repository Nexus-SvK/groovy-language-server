//! Prints the class and member nodes the mirror indexes for a file:
//! `cargo run --example dump_nodes -- <file.groovy> [--all]` (`--all`: every node, as JSON).
use groovyls_resolve::{Source, compile, dump};

fn main() -> Result<(), String> {
    let path = std::env::args().nth(1).ok_or("usage: dump_nodes <file>")?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let jdk = groovyls_classpath::jdk::find_jdk(Some(std::path::Path::new(
        "/usr/lib/jvm/temurin-21-jdk",
    )))
    .map(|(j, _)| j);
    let (cp, _) = groovyls_classpath::ClassPath::open(jdk, &[]).map_err(|e| e.to_string())?;
    let d = dump(&compile(
        &[Source {
            path: "X.groovy".into(),
            text,
        }],
        &cp,
    ));
    for f in d["files"].as_array().into_iter().flatten() {
        for (i, n) in f["nodes"].as_array().into_iter().flatten().enumerate() {
            let k = n["kind"].as_str().unwrap_or_default();
            if std::env::args().any(|a| a == "--all") {
                println!("{i} {n}");
            } else if k.contains("Class")
                || matches!(
                    k,
                    "MethodNode" | "ConstructorNode" | "FieldNode" | "PropertyNode"
                )
            {
                println!(
                    "{i} {k} {} parent={} line={}",
                    n["name"], n["parent"], n["line"]
                );
            }
        }
    }
    Ok(())
}
