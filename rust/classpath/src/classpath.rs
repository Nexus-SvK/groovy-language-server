//! The class path the server reads: the JDK, then `groovy.classpath` jars (and class folders).

use std::collections::HashMap;
use std::path::PathBuf;

use crate::Error;
use crate::classfile::{ClassFile, read_class};
use crate::jar::{ClassDir, Jar};
use crate::jdk::{Jdk, JdkLayout};
use crate::jimage::ModulesImage;
use crate::modules::{Loader, ModuleGraph, module_graph};

/// The JDK classes that `ClassHelper.make(String)` returns as reflection-backed nodes of the
/// server's own JVM (`ClassHelper.classes`, Groovy 4.0.26), whatever the class path holds.
/// The Groovy types in that array (`groovy.lang.Closure`, `GString`, `Script`, ...) are not JDK
/// classes and are not provided by this crate.
pub const CORE_JDK_TYPES: &[&str] = &[
    "java.lang.Object",
    "java.lang.Boolean",
    "java.lang.Character",
    "java.lang.Byte",
    "java.lang.Short",
    "java.lang.Integer",
    "java.lang.Long",
    "java.lang.Double",
    "java.lang.Float",
    "java.math.BigDecimal",
    "java.math.BigInteger",
    "java.lang.Number",
    "java.lang.Void",
    "java.lang.Class",
    "java.util.List",
    "java.util.Map",
    "java.util.Iterator",
    "java.util.regex.Pattern",
    "java.lang.String",
];

pub fn is_core_type(name: &str) -> bool {
    CORE_JDK_TYPES.contains(&name)
}

/// Where a class file came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A JDK module (JDK 9+), with its loader.
    JdkModule {
        module: String,
        loader: Loader,
    },
    /// JDK 8 `rt.jar`.
    JdkRtJar(PathBuf),
    Jar(PathBuf),
    Dir(PathBuf),
}

/// How Groovy's resolution would see a class (research/class-files.md 1.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// ASM-decompiled (`DecompiledClassNode`): JDK boot/platform modules, rt.jar, jars.
    Decompiled(ClassFile, Origin),
    /// Loaded by class loading and built by reflection (`ClassHelper.make(Class)`): the core
    /// types above and classes of application-loader JDK modules.
    Reflected(ClassFile, Origin),
    Unresolved,
}

enum JdkClasses {
    None,
    Modules {
        image: Box<ModulesImage>,
        graph: ModuleGraph,
        package_module: HashMap<String, String>,
    },
    RtJar(Jar),
}

enum Entry {
    Jar(Jar),
    Dir(ClassDir),
}

pub struct ClassPath {
    jdk: Option<Jdk>,
    feature_version: u32,
    jdk_classes: JdkClasses,
    entries: Vec<Entry>,
}

impl std::fmt::Debug for ClassPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClassPath")
            .field("jdk", &self.jdk)
            .field("entries", &self.entries.len())
            .finish()
    }
}

/// `java/util/Map$Entry.class` for `java.util.Map$Entry`.
pub fn resource_path(binary_name: &str) -> String {
    format!("{}.class", binary_name.replace('.', "/"))
}

/// `java.util.Map$Entry` for `java/util/Map$Entry.class`.
pub fn binary_name(resource: &str) -> String {
    resource.trim_end_matches(".class").replace('/', ".")
}

impl ClassPath {
    /// Opens the JDK (if any) and the class path entries: jar files and class folders, in
    /// order. Entries that cannot be opened are skipped and returned as errors.
    pub fn open(jdk: Option<Jdk>, entries: &[PathBuf]) -> Result<(ClassPath, Vec<Error>), Error> {
        let mut feature_version = jdk.as_ref().map_or(0, |j| j.feature_version);
        let jdk_classes = match jdk.as_ref().map(|j| &j.layout) {
            None => JdkClasses::None,
            Some(JdkLayout::Modules(path)) => {
                let image = ModulesImage::open(path)?;
                let graph = module_graph(&image)?;
                let mut package_module = HashMap::new();
                for (module, path) in image.class_entries() {
                    if let Some(i) = path.rfind('/') {
                        package_module
                            .entry(path[..i].to_string())
                            .or_insert_with(|| module.to_string());
                    }
                }
                if feature_version == 0
                    && let Some((_, bytes)) = image.read_class("java/lang/Object.class")?
                {
                    feature_version =
                        u32::from(read_class(&bytes)?.major_version).saturating_sub(44);
                }
                JdkClasses::Modules {
                    image: Box::new(image),
                    graph,
                    package_module,
                }
            }
            Some(JdkLayout::RtJar(path)) => JdkClasses::RtJar(Jar::open(path, 8)?),
        };
        let mut errors = Vec::new();
        let mut opened = Vec::new();
        for p in entries {
            if p.is_dir() {
                opened.push(Entry::Dir(ClassDir::new(p)));
            } else {
                match Jar::open(p, feature_version) {
                    Ok(j) => opened.push(Entry::Jar(j)),
                    Err(e) => errors.push(e),
                }
            }
        }
        Ok((
            ClassPath {
                jdk,
                feature_version,
                jdk_classes,
                entries: opened,
            },
            errors,
        ))
    }

    pub fn jdk(&self) -> Option<&Jdk> {
        self.jdk.as_ref()
    }

    /// The feature version multi-release jars are resolved for.
    pub fn feature_version(&self) -> u32 {
        self.feature_version
    }

    pub fn module_graph(&self) -> Option<&ModuleGraph> {
        match &self.jdk_classes {
            JdkClasses::Modules { graph, .. } => Some(graph),
            _ => None,
        }
    }

    /// The module and loader of a JDK class (by resource path), if its module is in the boot
    /// layer. `None` for classes outside the boot layer and for JDK 8.
    fn jdk_module_of(&self, resource: &str) -> Option<(&str, Loader)> {
        let JdkClasses::Modules { image, graph, .. } = &self.jdk_classes else {
            return None;
        };
        let loc = image.class_location(resource)?;
        Some((loc.module.as_str(), graph.loader(&loc.module)?))
    }

    /// Whether `binary_name` lives in an application-loader JDK module (in the boot layer).
    pub fn is_app_module_class(&self, binary_name: &str) -> bool {
        matches!(
            self.jdk_module_of(&resource_path(binary_name)),
            Some((_, Loader::App))
        )
    }

    fn read_jdk(
        &self,
        resource: &str,
        want: impl Fn(Loader) -> bool,
    ) -> Result<Option<(Vec<u8>, Origin)>, Error> {
        match &self.jdk_classes {
            JdkClasses::None => Ok(None),
            JdkClasses::RtJar(jar) => Ok(jar
                .read_class(resource)?
                .map(|b| (b, Origin::JdkRtJar(jar.path().to_path_buf())))),
            JdkClasses::Modules { image, .. } => {
                let Some((module, loader)) = self.jdk_module_of(resource) else {
                    return Ok(None);
                };
                if !want(loader) {
                    return Ok(None);
                }
                let module = module.to_string();
                Ok(image
                    .read_class(resource)?
                    .map(|(_, b)| (b, Origin::JdkModule { module, loader })))
            }
        }
    }

    fn read_entries(&self, resource: &str) -> Result<Option<(Vec<u8>, Origin)>, Error> {
        for e in &self.entries {
            match e {
                Entry::Jar(j) => {
                    if let Some(b) = j.read_class(resource)? {
                        return Ok(Some((b, Origin::Jar(j.path().to_path_buf()))));
                    }
                }
                Entry::Dir(d) => {
                    if let Some(b) = d.read_class(resource)? {
                        return Ok(Some((b, Origin::Dir(d.root().to_path_buf()))));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Reads a class file the way the GroovyClassLoader finds it: boot and platform JDK
    /// modules (or rt.jar), then the class path entries in order, then application-loader JDK
    /// modules (reachable by class loading only).
    pub fn find(&self, binary_name: &str) -> Result<Option<(Vec<u8>, Origin)>, Error> {
        let resource = resource_path(binary_name);
        if let Some(found) = self.read_jdk(&resource, |l| l != Loader::App)? {
            return Ok(Some(found));
        }
        if let Some(found) = self.read_entries(&resource)? {
            return Ok(Some(found));
        }
        self.read_jdk(&resource, |l| l == Loader::App)
    }

    /// Resolves a binary name to the class Groovy's ClassNodeResolver would produce.
    pub fn resolve(&self, binary_name: &str) -> Result<Resolved, Error> {
        let Some((bytes, origin)) = self.find(binary_name)? else {
            return Ok(Resolved::Unresolved);
        };
        let class = read_class(&bytes)?;
        let reflected = is_core_type(binary_name)
            || matches!(
                origin,
                Origin::JdkModule {
                    loader: Loader::App,
                    ..
                }
            );
        Ok(if reflected {
            Resolved::Reflected(class, origin)
        } else {
            Resolved::Decompiled(class, origin)
        })
    }

    /// Every class resource path the class path offers, with where it comes from. A name in
    /// several places is listed once per place, in lookup order.
    pub fn class_resources(&self) -> Vec<(String, Origin)> {
        let mut out = Vec::new();
        match &self.jdk_classes {
            JdkClasses::None => {}
            JdkClasses::RtJar(jar) => {
                let origin = Origin::JdkRtJar(jar.path().to_path_buf());
                out.extend(jar.class_paths().map(|p| (p.to_string(), origin.clone())));
            }
            JdkClasses::Modules { image, graph, .. } => {
                for (module, path) in image.class_entries() {
                    if let Some(loader) = graph.loader(module) {
                        out.push((
                            path.to_string(),
                            Origin::JdkModule {
                                module: module.to_string(),
                                loader,
                            },
                        ));
                    }
                }
            }
        }
        for e in &self.entries {
            match e {
                Entry::Jar(j) => {
                    let origin = Origin::Jar(j.path().to_path_buf());
                    out.extend(j.class_paths().map(|p| (p.to_string(), origin.clone())));
                }
                Entry::Dir(d) => {
                    let origin = Origin::Dir(d.root().to_path_buf());
                    out.extend(d.class_paths().into_iter().map(|p| (p, origin.clone())));
                }
            }
        }
        out
    }

    /// Reads one class resource from a given origin (as listed by `class_resources`).
    pub fn read_from(&self, resource: &str, origin: &Origin) -> Result<Option<Vec<u8>>, Error> {
        match origin {
            Origin::JdkModule { .. } => match &self.jdk_classes {
                JdkClasses::Modules { image, .. } => {
                    Ok(image.read_class(resource)?.map(|(_, b)| b))
                }
                _ => Ok(None),
            },
            Origin::JdkRtJar(_) => match &self.jdk_classes {
                JdkClasses::RtJar(jar) => jar.read_class(resource),
                _ => Ok(None),
            },
            Origin::Jar(p) | Origin::Dir(p) => {
                for e in &self.entries {
                    match e {
                        Entry::Jar(j) if j.path() == p => return j.read_class(resource),
                        Entry::Dir(d) if d.root() == p => return d.read_class(resource),
                        _ => {}
                    }
                }
                Ok(None)
            }
        }
    }

    /// The package -> module map of a JDK 9+ image (packages in `/` form).
    pub fn jdk_package_modules(&self) -> Option<&HashMap<String, String>> {
        match &self.jdk_classes {
            JdkClasses::Modules { package_module, .. } => Some(package_module),
            _ => None,
        }
    }
}
