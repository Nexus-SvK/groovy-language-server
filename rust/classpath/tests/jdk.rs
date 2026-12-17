//! Tests against the JDKs installed on this machine: Temurin 21 (what the oracle runs on,
//! ADR-014) and the system JDK 25 (`lib/modules` read by the Rust server where Java fails).
//! A test whose JDK is missing prints a note and passes.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use groovyls_classpath::classfile::read_class;
use groovyls_classpath::classpath::is_core_type;
use groovyls_classpath::jdk::{JdkLayout, jdk_at};
use groovyls_classpath::jimage::{ByteOrder, JImage, ModulesImage};
use groovyls_classpath::modules::Loader;
use groovyls_classpath::{ClassIndex, ClassPath, NodeKind, class_facts_for};

const JDK21: &str = "/usr/lib/jvm/temurin-21-jdk";
const JDK25: &str = "/usr/lib/jvm/java-25-openjdk";

fn jdk_home(path: &str) -> Option<PathBuf> {
    let p = PathBuf::from(path);
    if p.join("lib/modules").is_file() {
        Some(p)
    } else {
        eprintln!("skipped: no JDK at {path}");
        None
    }
}

fn fixture_jar() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("oracle/fixture/fixture.jar")
}

/// Every resource of the image is found again by name through the perfect hash, and every
/// class file in it parses.
fn check_image(home: &Path, expect_version: (u16, u16)) {
    let image = JImage::open(&home.join("lib/modules")).unwrap();
    assert_eq!(image.version(), expect_version);
    assert_eq!(
        image.byte_order(),
        if cfg!(target_endian = "little") {
            ByteOrder::Little
        } else {
            ByteOrder::Big
        }
    );
    let locations = image.locations().unwrap();
    assert!(locations.len() > 10_000);
    let mut classes = 0;
    let mut compressed = 0;
    let mut failures = Vec::new();
    for loc in &locations {
        let found = image.find(&loc.full_name()).unwrap();
        assert_eq!(found.as_ref(), Some(loc), "{}", loc.full_name());
        if loc.compressed != 0 {
            compressed += 1;
        }
        if loc.extension == "class" && loc.module != "modules" && loc.module != "packages" {
            let bytes = image.read(loc).unwrap();
            assert_eq!(bytes.len() as u64, loc.uncompressed);
            if let Err(e) = read_class(&bytes) {
                failures.push(format!("{}: {e}", loc.full_name()));
            }
            classes += 1;
        }
    }
    assert!(
        failures.is_empty(),
        "{} classes failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(
        image
            .find("/java.base/java/lang/NoSuchClass.class")
            .unwrap()
            .is_none()
    );
    eprintln!(
        "{}: {} resources, {classes} classes parsed, {compressed} compressed",
        home.display(),
        locations.len()
    );
}

#[test]
fn jdk21_image_reads_every_class() {
    let Some(home) = jdk_home(JDK21) else { return };
    check_image(&home, (1, 0));
}

#[test]
fn jdk25_image_reads_every_class() {
    let Some(home) = jdk_home(JDK25) else { return };
    check_image(&home, (1, 0));
}

#[test]
fn jdk25_class_facts_and_index() {
    let Some(home) = jdk_home(JDK25) else { return };
    let jdk = jdk_at(&home).unwrap();
    assert_eq!(jdk.feature_version, 25);
    assert!(matches!(jdk.layout, JdkLayout::Modules(_)));
    let (cp, errors) = ClassPath::open(Some(jdk), &[fixture_jar()]).unwrap();
    assert!(errors.is_empty());

    // Class version 69 is read (Groovy 4.0.26's ASM rejects it, ADR-014).
    let (bytes, _) = cp.find("java.util.ArrayList").unwrap().unwrap();
    assert_eq!(read_class(&bytes).unwrap().major_version, 69);

    let list = class_facts_for(&cp, "java.util.ArrayList")
        .unwrap()
        .unwrap();
    assert_eq!(list.kind, NodeKind::Decompiled);
    assert_eq!(
        list.super_class.as_ref().unwrap().name,
        "java.util.AbstractList"
    );
    let add = list
        .methods
        .iter()
        .find(|m| m.name == "add" && m.parameters.len() == 1)
        .unwrap();
    assert_eq!(add.parameters[0].name, "param0");
    assert!(add.parameters[0].ty.placeholder);

    let string = class_facts_for(&cp, "java.lang.String").unwrap().unwrap();
    assert_eq!(string.kind, NodeKind::Reflected);
    let substring = string
        .methods
        .iter()
        .find(|m| m.name == "substring")
        .unwrap();
    assert_eq!(substring.parameters[0].name, "arg0");

    // Application-loader modules are reflection-backed, modules outside the boot layer absent.
    let graph = cp.module_graph().unwrap();
    assert_eq!(graph.loader("java.base"), Some(Loader::Boot));
    assert_eq!(graph.loader("java.sql"), Some(Loader::Platform));
    assert_eq!(graph.loader("jdk.compiler"), Some(Loader::App));
    assert_eq!(graph.loader("jdk.incubator.vector"), None);
    let tree = class_facts_for(&cp, "com.sun.source.tree.Tree")
        .unwrap()
        .unwrap();
    assert_eq!(tree.kind, NodeKind::Reflected);
    assert!(
        class_facts_for(&cp, "jdk.incubator.vector.Vector")
            .unwrap()
            .is_none()
    );

    // Multi-release jar resolved for 25: META-INF/versions/22 wins.
    let versioned = class_facts_for(&cp, "fixture.Versioned").unwrap().unwrap();
    let names: BTreeSet<&str> = versioned.methods.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, BTreeSet::from(["base", "v22"]));

    let index = ClassIndex::build(&cp).unwrap();
    assert!(index.classes.contains_key("java.util.ArrayList"));
    assert!(index.classes.contains_key("fixture.Generic$Nested"));
    assert!(!index.classes.contains_key("java.lang.Object"));
    let entry = &index.classes["java.util.Map$Entry"];
    assert_eq!(entry.simple_name, "Entry");
    assert!(entry.is_interface);
    assert!(index.classes["java.time.DayOfWeek"].is_enum);
    assert!(
        index.packages.contains("java.util")
            && index.packages.contains("java")
            && index.packages.contains("")
    );
}

#[test]
fn jdk21_multi_release_and_lookup_order() {
    let Some(home) = jdk_home(JDK21) else { return };
    let jdk = jdk_at(&home).unwrap();
    assert_eq!(jdk.feature_version, 21);
    let (cp, _) = ClassPath::open(Some(jdk), &[fixture_jar()]).unwrap();
    let versioned = class_facts_for(&cp, "fixture.Versioned").unwrap().unwrap();
    let names: BTreeSet<&str> = versioned.methods.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, BTreeSet::from(["base", "v11"]));
    for core in [
        "java.lang.Object",
        "java.util.List",
        "java.util.Map",
        "java.lang.Integer",
    ] {
        assert!(is_core_type(core));
        assert_eq!(
            class_facts_for(&cp, core).unwrap().unwrap().kind,
            NodeKind::Reflected
        );
    }
}

#[test]
fn no_jdk_is_an_empty_source() {
    let (cp, errors) = ClassPath::open(None, &[fixture_jar()]).unwrap();
    assert!(errors.is_empty());
    assert!(class_facts_for(&cp, "java.lang.String").unwrap().is_none());
    // Without a JDK, multi-release entries are not used (feature version 0).
    let versioned = class_facts_for(&cp, "fixture.Versioned").unwrap().unwrap();
    assert_eq!(versioned.methods.len(), 1);
    let index = ClassIndex::build(&cp).unwrap();
    assert!(index.classes.keys().all(|k| k.starts_with("fixture.")));
}

#[test]
fn modules_image_lists_classes_by_module() {
    let Some(home) = jdk_home(JDK25) else { return };
    let image = ModulesImage::open(&home.join("lib/modules")).unwrap();
    let loc = image.class_location("java/util/ArrayList.class").unwrap();
    assert_eq!(loc.module, "java.base");
    assert!(image.module_names().any(|m| m == "java.sql"));
}
