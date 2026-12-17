//! Front end, unit 3: reads JDK and class path class files for the Groovy language server
//! (ADR-001, ADR-008, ADR-013) and builds the class-name index used by completion.
//!
//! - [`jdk`]: finds the JDK (`groovy.java.home`, `JAVA_HOME`, `java` on `PATH`).
//! - [`jimage`]: reads JDK 9+ `lib/modules`; [`jar`]: jars (multi-release) and class folders.
//! - [`classpath::ClassPath`]: looks classes up in the order the Java server's
//!   GroovyClassLoader does and tells decompiled from reflection-backed nodes.
//! - [`classfile`] + [`signature`]: the class-file facts; [`groovy`]: those facts as Groovy's
//!   ClassNode / MethodNode / FieldNode show them to the providers.
//! - [`index::ClassIndex`]: the ClassGraph scan result (class and package names).

#![forbid(unsafe_code)]

pub mod bundled;
pub mod classfile;
pub mod classpath;
pub mod groovy;
pub mod index;
pub mod jar;
pub mod jdk;
pub mod jimage;
pub mod modules;
pub mod signature;

pub use classpath::{ClassPath, Origin, Resolved};
pub use groovy::{ClassFacts, NodeKind, class_facts};
pub use index::ClassIndex;
pub use jdk::{Jdk, JdkLayout, find_jdk};

use std::fmt;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Io(PathBuf, String),
    /// A jimage or jar that cannot be read.
    Format(PathBuf, String),
    /// A class file cafebabe rejects.
    ClassFormat(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(p, e) => write!(f, "{}: {e}", p.display()),
            Error::Format(p, e) => write!(f, "{}: {e}", p.display()),
            Error::ClassFormat(e) => write!(f, "bad class file: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// Resolves a class and returns its facts as Groovy shows them, or `None` when Groovy could not
/// resolve it.
pub fn class_facts_for(cp: &ClassPath, binary_name: &str) -> Result<Option<ClassFacts>, Error> {
    let backing = |n: &str| classpath::is_core_type(n) || cp.is_app_module_class(n);
    Ok(match cp.resolve(binary_name)? {
        Resolved::Decompiled(c, _) => Some(class_facts(&c, NodeKind::Decompiled, &backing)),
        Resolved::Reflected(c, _) => {
            let mut facts = class_facts(&c, NodeKind::Reflected, &backing);
            if classpath::is_core_type(binary_name) {
                bundled::apply_core_order(&mut facts);
            }
            Some(facts)
        }
        // Groovy's own classes come from the embedded table (ADR-015).
        Resolved::Unresolved => bundled::groovy_class(binary_name),
    })
}
