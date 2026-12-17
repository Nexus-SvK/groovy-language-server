//! Which JDK modules the Java server can see, and through which class loader.
//!
//! The Java server runs from the class path, so its boot layer holds the default root modules
//! (every system module that exports a package without qualification and is not marked
//! DO_NOT_RESOLVE_BY_DEFAULT) and what they require, with service binding (JEP 261). Groovy
//! resolves through a GroovyClassLoader whose parent is the platform loader: classes of boot
//! and platform modules are found as `.class` resources and decompiled, classes of application
//! loader modules only by class loading, which gives a reflection-backed ClassNode. Modules
//! outside the boot layer are not visible at all. The loader of each module is read from the
//! JDK's own generated `jdk.internal.module.ModuleLoaderMap`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::Error;
use crate::classfile::{REQUIRES_STATIC_PHASE, read_class, static_string_sets};
use crate::jimage::ModulesImage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Loader {
    Boot,
    Platform,
    App,
}

#[derive(Debug, Clone, Default)]
pub struct ModuleGraph {
    /// Modules of the boot layer, with their loader.
    pub boot_layer: BTreeMap<String, Loader>,
    /// Every module in the image.
    pub all: BTreeSet<String>,
}

impl ModuleGraph {
    pub fn loader(&self, module: &str) -> Option<Loader> {
        self.boot_layer.get(module).copied()
    }
}

fn loader_lists(image: &ModulesImage) -> Result<(BTreeSet<String>, BTreeSet<String>), Error> {
    let mut boot = BTreeSet::new();
    let mut platform = BTreeSet::new();
    for class in [
        "jdk/internal/module/ModuleLoaderMap$Modules.class",
        "jdk/internal/module/ModuleLoaderMap.class",
    ] {
        if let Some((_, bytes)) = image.read_class(class)? {
            for (field, names) in static_string_sets(&bytes)? {
                match field.as_str() {
                    "bootModules" | "BOOT_MODULES" => boot.extend(names),
                    "platformModules" | "PLATFORM_MODULES" => platform.extend(names),
                    _ => {}
                }
            }
        }
        if !boot.is_empty() {
            break;
        }
    }
    Ok((boot, platform))
}

pub fn module_graph(image: &ModulesImage) -> Result<ModuleGraph, Error> {
    let mut infos = HashMap::new();
    for name in image.module_names() {
        if let Some(bytes) = image.read_module_info(name)?
            && let Some(m) = read_class(&bytes)?.module
        {
            infos.insert(m.name.clone(), m);
        }
    }
    let (boot, platform) = loader_lists(image)?;
    let all: BTreeSet<String> = infos.keys().cloned().collect();

    // Default roots (jdk.internal.module.DefaultRoots).
    let mut layer: BTreeSet<String> = infos
        .values()
        .filter(|m| !m.do_not_resolve_by_default && m.exports.iter().any(|(_, to)| to.is_empty()))
        .map(|m| m.name.clone())
        .collect();
    // Resolve requires, then bind services, until nothing changes.
    loop {
        let mut changed = false;
        let mut queue: Vec<String> = layer.iter().cloned().collect();
        while let Some(name) = queue.pop() {
            let Some(m) = infos.get(&name) else { continue };
            for (req, flags) in &m.requires {
                if flags & REQUIRES_STATIC_PHASE != 0 {
                    continue;
                }
                if infos.contains_key(req) && layer.insert(req.clone()) {
                    changed = true;
                    queue.push(req.clone());
                }
            }
        }
        let used: BTreeSet<&String> = layer
            .iter()
            .filter_map(|n| infos.get(n))
            .flat_map(|m| m.uses.iter())
            .collect();
        let providers: Vec<String> = infos
            .values()
            .filter(|m| {
                !layer.contains(&m.name) && m.provides.iter().any(|(s, _)| used.contains(s))
            })
            .map(|m| m.name.clone())
            .collect();
        for p in providers {
            changed |= layer.insert(p);
        }
        if !changed {
            break;
        }
    }
    let boot_layer = layer
        .into_iter()
        .map(|m| {
            let l = if boot.is_empty() || boot.contains(&m) {
                Loader::Boot
            } else if platform.contains(&m) {
                Loader::Platform
            } else {
                Loader::App
            };
            (m, l)
        })
        .collect();
    Ok(ModuleGraph { boot_layer, all })
}
