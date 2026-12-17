//! A unit 4 corpus case (`corpus/<case>/`): the workspace the resolution oracle compiled, built
//! the same way and compiled in the Java server's order.

use std::fs;
use std::path::{Path, PathBuf};

use groovyls_classpath::{ClassPath, jdk};
use serde_json::Value;

use crate::{Source, compile, compile_order, dump};

fn files_under(dir: &Path, base: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            files_under(&p, base, out);
        } else if p.extension().is_some_and(|x| x == "groovy")
            && let Ok(rel) = p.strip_prefix(base)
        {
            out.push(rel.to_string_lossy().into_owned());
        }
    }
}

/// Compiles a case and returns the oracle-shaped JSON. `root_uri` is the workspace root the
/// oracle used (its `root`), which decides the order of open files.
pub fn compile_case(
    case: &Path,
    root_uri: &str,
    java_home: Option<&Path>,
) -> Result<Value, String> {
    let open: Vec<String> = fs::read_to_string(case.join("open.txt"))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_owned)
        .collect();
    let mut disk = Vec::new();
    files_under(&case.join("disk"), &case.join("disk"), &mut disk);
    let disk: Vec<String> = disk.into_iter().filter(|d| !open.contains(d)).collect();
    let order = compile_order(root_uri, &disk, &open);
    let sources: Vec<Source> = order
        .iter()
        .map(|rel| {
            let path = if open.contains(rel) {
                case.join("open").join(rel)
            } else {
                case.join("disk").join(rel)
            };
            Source {
                path: rel.clone(),
                text: fs::read_to_string(path).unwrap_or_default(),
            }
        })
        .collect();
    let jdk = jdk::find_jdk(java_home).map(|(j, _)| j);
    let classpath: Vec<PathBuf> = fs::read_to_string(case.join("classpath.txt"))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| case.join(l.trim()))
        .collect();
    let (cp, _) = ClassPath::open(jdk, &classpath).map_err(|e| e.to_string())?;
    Ok(dump(&compile(&sources, &cp)))
}
