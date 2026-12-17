//! The class-name index the Java server gets from ClassGraph for completion
//! (`GroovyServices.java:426-428`, used in `CompletionProvider.java`).
//!
//! Checked against `oracle/` on Temurin 21: ClassGraph lists the public classes (by the class
//! file's own `access_flags`, so a `protected` nested class counts and a `private` one does
//! not) of every boot-layer JDK module and of the class path jars; nested classes appear as
//! `Outer$Inner`. Packages are those of the listed classes plus all their parent packages and
//! the root package `""`.

use std::collections::{BTreeMap, BTreeSet};

use crate::Error;
use crate::classfile::{ACC_ANNOTATION, ACC_ENUM, ACC_INTERFACE, ACC_PUBLIC};
use crate::classpath::{ClassPath, binary_name};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// After the last `.` or `$` (`Entry` for `java.util.Map$Entry`).
    pub simple_name: String,
    /// Before the last `.`, `""` for the default package.
    pub package_name: String,
    pub is_interface: bool,
    pub is_enum: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClassIndex {
    /// Binary name (`java.util.Map$Entry`) -> entry.
    pub classes: BTreeMap<String, IndexEntry>,
    pub packages: BTreeSet<String>,
}

/// Reads `access_flags` and `this_class` from the head of a class file without parsing the
/// rest (the constant pool must be walked to find them).
pub fn class_header(bytes: &[u8]) -> Option<(u16, String)> {
    let u2 = |i: usize| -> Option<u16> {
        Some(u16::from_be_bytes([*bytes.get(i)?, *bytes.get(i + 1)?]))
    };
    if bytes.get(0..4)? != [0xCA, 0xFE, 0xBA, 0xBE] {
        return None;
    }
    let count = usize::from(u2(8)?);
    let mut utf8: Vec<Option<(usize, usize)>> = vec![None; count];
    let mut class_name_index: Vec<u16> = vec![0; count];
    let mut pos = 10;
    let mut i = 1;
    while i < count {
        let tag = *bytes.get(pos)?;
        pos += 1;
        match tag {
            1 => {
                let len = usize::from(u2(pos)?);
                utf8[i] = Some((pos + 2, len));
                pos += 2 + len;
            }
            7 => {
                class_name_index[i] = u2(pos)?;
                pos += 2;
            }
            8 | 16 | 19 | 20 => pos += 2,
            15 => pos += 3,
            3 | 4 | 9 | 10 | 11 | 12 | 17 | 18 => pos += 4,
            5 | 6 => {
                pos += 8;
                i += 1;
            }
            _ => return None,
        }
        i += 1;
    }
    let access = u2(pos)?;
    let this = usize::from(u2(pos + 2)?);
    let (start, len) = (*utf8.get(usize::from(*class_name_index.get(this)?))?)?;
    let name = String::from_utf8_lossy(bytes.get(start..start + len)?).into_owned();
    Some((access, name.replace('/', ".")))
}

impl ClassIndex {
    /// Builds the index from every class the class path offers (first occurrence of a name
    /// wins, in lookup order).
    pub fn build(cp: &ClassPath) -> Result<ClassIndex, Error> {
        let mut index = ClassIndex::default();
        let mut seen = BTreeSet::new();
        for (resource, origin) in cp.class_resources() {
            let file = resource.rsplit('/').next().unwrap_or(&resource);
            if file == "module-info.class" || file == "package-info.class" {
                continue;
            }
            if !seen.insert(resource.clone()) {
                continue;
            }
            let Some(bytes) = cp.read_from(&resource, &origin)? else {
                continue;
            };
            let Some((access, name)) = class_header(&bytes) else {
                continue;
            };
            let access = u32::from(access);
            // ClassGraph never lists java.lang.Object.
            if access & ACC_PUBLIC == 0
                || name != binary_name(&resource)
                || name == "java.lang.Object"
            {
                continue;
            }
            index.add(&name, access);
        }
        Ok(index)
    }

    fn add(&mut self, name: &str, access: u32) {
        let package_name = name.rfind('.').map_or("", |i| &name[..i]);
        // ClassInfo.getSimpleName(): after the last '.' or '$'.
        let simple_name = name.rfind(['.', '$']).map_or(name, |i| &name[i + 1..]);
        self.classes.insert(
            name.to_string(),
            IndexEntry {
                simple_name: simple_name.to_string(),
                package_name: package_name.to_string(),
                is_interface: access & ACC_INTERFACE != 0 && access & ACC_ANNOTATION == 0,
                is_enum: access & ACC_ENUM != 0,
            },
        );
        let mut p = package_name;
        loop {
            self.packages.insert(p.to_string());
            match p.rfind('.') {
                Some(i) => p = &p[..i],
                None if !p.is_empty() => p = "",
                None => break,
            }
        }
    }
}
