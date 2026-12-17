//! Jars and class folders (ADR-013).
//!
//! A jar is opened once; only the central directory is read up front and a class is inflated on
//! first lookup. Multi-release jars resolve each name to the highest `META-INF/versions/N/`
//! entry with 9 <= N <= the selected JDK's feature version, else the root entry, as
//! `JarFile.runtimeVersion()` does for the JVM that runs the Java server.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use zip::ZipArchive;

use crate::Error;

const VERSIONS_PREFIX: &str = "META-INF/versions/";

pub struct Jar {
    path: PathBuf,
    archive: Mutex<ZipArchive<File>>,
    /// Class resource path (`a/b/C.class`) -> entry name to read for it.
    classes: HashMap<String, String>,
    multi_release: bool,
}

impl std::fmt::Debug for Jar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Jar")
            .field("path", &self.path)
            .field("classes", &self.classes.len())
            .finish()
    }
}

fn zip_err(path: &Path, e: zip::result::ZipError) -> Error {
    Error::Format(path.to_path_buf(), e.to_string())
}

/// `Multi-Release: true` in the main section of a manifest (case-insensitive value).
fn manifest_is_multi_release(manifest: &str) -> bool {
    for line in manifest.lines() {
        if line.trim().is_empty() {
            break; // end of the main section
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("Multi-Release")
            && v.trim().eq_ignore_ascii_case("true")
        {
            return true;
        }
    }
    false
}

impl Jar {
    pub fn open(path: &Path, feature_version: u32) -> Result<Jar, Error> {
        let file = File::open(path).map_err(|e| Error::Io(path.to_path_buf(), e.to_string()))?;
        let mut archive = ZipArchive::new(file).map_err(|e| zip_err(path, e))?;
        let names: Vec<String> = archive
            .file_names()
            .filter_map(Result::ok)
            .map(|n| n.into_owned())
            .collect();
        let multi_release = match archive.by_name("META-INF/MANIFEST.MF") {
            Ok(mut f) => {
                let mut s = String::new();
                f.read_to_string(&mut s).is_ok() && manifest_is_multi_release(&s)
            }
            Err(_) => false,
        };
        let mut classes: HashMap<String, String> = HashMap::new();
        let mut best: HashMap<String, u32> = HashMap::new();
        for name in names {
            if !name.ends_with(".class") {
                continue;
            }
            if let Some(rest) = name.strip_prefix(VERSIONS_PREFIX) {
                if !multi_release {
                    continue;
                }
                let Some((v, inner)) = rest.split_once('/') else {
                    continue;
                };
                let Ok(v) = v.parse::<u32>() else { continue };
                if v < 9 || v > feature_version {
                    continue;
                }
                if best.get(inner).is_none_or(|&b| v > b) {
                    best.insert(inner.to_string(), v);
                    classes.insert(inner.to_string(), name.clone());
                }
            } else if !best.contains_key(&name) {
                classes.insert(name.clone(), name);
            }
        }
        Ok(Jar {
            path: path.to_path_buf(),
            archive: Mutex::new(archive),
            classes,
            multi_release,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_multi_release(&self) -> bool {
        self.multi_release
    }

    /// Class resource paths (`a/b/C.class`), after multi-release resolution.
    pub fn class_paths(&self) -> impl Iterator<Item = &str> {
        self.classes.keys().map(String::as_str)
    }

    /// The bytes for a class resource path, from the entry multi-release resolution picked.
    pub fn read_class(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
        let Some(entry) = self.classes.get(path) else {
            return Ok(None);
        };
        let mut archive = self
            .archive
            .lock()
            .map_err(|_| Error::Format(self.path.clone(), "jar lock poisoned".into()))?;
        let mut f = archive.by_name(entry).map_err(|e| zip_err(&self.path, e))?;
        let mut buf = Vec::with_capacity(usize::try_from(f.size()).unwrap_or(0));
        f.read_to_end(&mut buf)
            .map_err(|e| Error::Io(self.path.clone(), e.to_string()))?;
        Ok(Some(buf))
    }
}

/// A folder of class files (`a/b/C.class` under the root).
#[derive(Debug)]
pub struct ClassDir {
    root: PathBuf,
}

impl ClassDir {
    pub fn new(root: &Path) -> ClassDir {
        ClassDir {
            root: root.to_path_buf(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn class_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "class")
                    && let Ok(rel) = p.strip_prefix(&self.root)
                {
                    let parts: Vec<String> = rel
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect();
                    out.push(parts.join("/"));
                }
            }
        }
        out
    }

    pub fn read_class(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
        let mut p = self.root.clone();
        for part in path.split('/') {
            p.push(part);
        }
        match std::fs::read(&p) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::Io(p, e.to_string())),
        }
    }
}

/// Expands `groovy.classpath` as `CompilationUnitFactory.getClasspathList` does
/// (`CompilationUnitFactory.java:129-158`): `dir/*` or a folder adds each `*.jar` file directly
/// inside it (not recursive, class folders are ignored), a file is kept if its name ends in
/// `.jar`, missing paths are dropped.
pub fn expand_classpath_setting(entries: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in entries {
        let (entry, must_be_dir) = match entry.strip_suffix('*') {
            Some(e) => (e, true),
            None => (entry.as_str(), false),
        };
        let p = Path::new(entry);
        if p.is_dir() {
            // File.listFiles() order is the directory's order; sort for stability.
            let Ok(rd) = std::fs::read_dir(p) else {
                continue;
            };
            let mut jars: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|c| {
                    c.is_file()
                        && c.file_name()
                            .is_some_and(|n| n.to_string_lossy().ends_with(".jar"))
                })
                .collect();
            jars.sort();
            out.extend(jars);
        } else if !must_be_dir && p.is_file() && entry.ends_with(".jar") {
            out.push(p.to_path_buf());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_flag() {
        assert!(manifest_is_multi_release(
            "Manifest-Version: 1.0\r\nMulti-Release: true\r\n"
        ));
        assert!(manifest_is_multi_release("multi-release: TRUE\n"));
        assert!(!manifest_is_multi_release(
            "Manifest-Version: 1.0\n\nName: x\nMulti-Release: true\n"
        ));
        assert!(!manifest_is_multi_release("Multi-Release: false\n"));
    }
}
