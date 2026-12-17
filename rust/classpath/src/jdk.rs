//! Finding the JDK whose classes the server reads (ADR-008).
//!
//! Order, as the VS Code extension's `findJava.ts:30-63` picks the JVM that runs the Java
//! server: the `groovy.java.home` setting (when set but unusable, no fallback), then
//! `JAVA_HOME`, then `java` on `PATH` (symlinks resolved, two levels up). No JDK found is not an
//! error: the caller gets `None` and reads no JDK classes.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Where a JDK keeps its classes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JdkLayout {
    /// JDK 9+: `lib/modules`.
    Modules(PathBuf),
    /// JDK 8: `jre/lib/rt.jar` (or `lib/rt.jar` of a JRE).
    RtJar(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jdk {
    pub home: PathBuf,
    /// Feature version: 8, 11, 21, 25...
    pub feature_version: u32,
    pub layout: JdkLayout,
}

/// Which rule found the JDK.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JdkSource {
    Setting,
    JavaHome,
    Path,
}

fn java_executable() -> &'static str {
    if cfg!(windows) { "java.exe" } else { "java" }
}

fn is_file(p: &Path) -> bool {
    p.metadata().map(|m| m.is_file()).unwrap_or(false)
}

/// Reads a JDK at `home`: needs `bin/java` (as findJava.ts validates) and a class store.
pub fn jdk_at(home: &Path) -> Option<Jdk> {
    if !is_file(&home.join("bin").join(java_executable())) {
        return None;
    }
    let layout = if is_file(&home.join("lib").join("modules")) {
        JdkLayout::Modules(home.join("lib").join("modules"))
    } else if is_file(&home.join("jre").join("lib").join("rt.jar")) {
        JdkLayout::RtJar(home.join("jre").join("lib").join("rt.jar"))
    } else if is_file(&home.join("lib").join("rt.jar")) {
        JdkLayout::RtJar(home.join("lib").join("rt.jar"))
    } else {
        return None;
    };
    let feature_version = release_feature_version(home).unwrap_or(match layout {
        JdkLayout::RtJar(_) => 8,
        // Without a `release` file, the caller can still read java.base's class version.
        JdkLayout::Modules(_) => 0,
    });
    Some(Jdk {
        home: home.to_path_buf(),
        feature_version,
        layout,
    })
}

/// `JAVA_VERSION="21.0.13.1"` -> 21, `"1.8.0_452"` -> 8, from `<home>/release`.
pub fn release_feature_version(home: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(home.join("release")).ok()?;
    let line = text.lines().find(|l| l.starts_with("JAVA_VERSION="))?;
    let v = line
        .trim_start_matches("JAVA_VERSION=")
        .trim()
        .trim_matches('"');
    parse_feature_version(v)
}

pub fn parse_feature_version(v: &str) -> Option<u32> {
    let mut parts = v.split(|c: char| !c.is_ascii_digit());
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

/// Finds the JDK with the given inputs (pure, for tests): the setting, `JAVA_HOME`, `PATH`.
pub fn find_jdk_with(
    setting: Option<&Path>,
    java_home: Option<&OsStr>,
    path: Option<&OsStr>,
) -> Option<(Jdk, JdkSource)> {
    if let Some(home) = setting.filter(|p| !p.as_os_str().is_empty()) {
        // findJava.ts: an explicit setting gets no fallback.
        return jdk_at(home).map(|j| (j, JdkSource::Setting));
    }
    if let Some(home) = java_home.filter(|h| !h.is_empty())
        && let Some(j) = jdk_at(Path::new(home))
    {
        return Some((j, JdkSource::JavaHome));
    }
    let path = path?;
    for dir in std::env::split_paths(path) {
        let exe = dir.join(java_executable());
        if !is_file(&exe) {
            continue;
        }
        let Ok(real) = std::fs::canonicalize(&exe) else {
            continue;
        };
        // <home>/bin/java, or <home>/jre/bin/java of a JDK 8.
        let Some(home) = real.parent().and_then(Path::parent) else {
            continue;
        };
        if let Some(j) = jdk_at(home) {
            return Some((j, JdkSource::Path));
        }
        if home.file_name() == Some(OsStr::new("jre"))
            && let Some(j) = home.parent().and_then(jdk_at)
        {
            return Some((j, JdkSource::Path));
        }
        // findJava.ts stops at the first `java` on PATH.
        return None;
    }
    None
}

/// Finds the JDK from the `groovy.java.home` setting and this process's environment.
pub fn find_jdk(setting: Option<&Path>) -> Option<(Jdk, JdkSource)> {
    let java_home = std::env::var_os("JAVA_HOME");
    let path = std::env::var_os("PATH");
    find_jdk_with(setting, java_home.as_deref(), path.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_versions() {
        assert_eq!(parse_feature_version("21.0.13.1"), Some(21));
        assert_eq!(parse_feature_version("1.8.0_452"), Some(8));
        assert_eq!(parse_feature_version("25"), Some(25));
        assert_eq!(parse_feature_version("27-ea"), Some(27));
        assert_eq!(parse_feature_version(""), None);
    }

    #[test]
    fn nothing_found_is_none() {
        assert_eq!(find_jdk_with(None, None, None), None);
        let missing = Path::new("/nonexistent/jdk");
        assert_eq!(find_jdk_with(Some(missing), None, None), None);
    }
}
