//! Tests on files built here: jimages in both byte orders, format 1.1 (attribute kind 8) and
//! with zip-compressed resources (no installed JDK has those), JDK discovery, and the
//! `groovy.classpath` expansion rules.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::Write;
use std::path::{Path, PathBuf};

use groovyls_classpath::jar::expand_classpath_setting;
use groovyls_classpath::jdk::{JdkLayout, JdkSource, find_jdk_with, jdk_at};
use groovyls_classpath::jimage::{JImage, ModulesImage, hash_code};

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("groovyls-classpath-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Res {
    module: &'static str,
    parent: &'static str,
    base: &'static str,
    ext: &'static str,
    data: Vec<u8>,
    compress: bool,
    preview_flags: bool,
}

/// Writes a jimage the way `ImageFileCreator` lays it out.
fn write_jimage(path: &Path, big_endian: bool, minor: u16, resources: &[Res]) {
    let u32b = |v: u32| {
        if big_endian {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let u64b = |v: u64| {
        if big_endian {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let mut strings: Vec<u8> = vec![0];
    let intern = |s: &str, strings: &mut Vec<u8>| -> u64 {
        if s.is_empty() {
            return 0;
        }
        let off = strings.len() as u64;
        strings.extend_from_slice(s.as_bytes());
        strings.push(0);
        off
    };
    let zip_name = intern("zip", &mut strings);
    let mut content: Vec<u8> = Vec::new();
    let mut locations: Vec<u8> = Vec::new();
    let mut location_offsets = Vec::new();
    let mut names = Vec::new();
    for r in resources {
        let offset = content.len() as u64;
        let (stored, compressed) = if r.compress {
            let mut enc =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            enc.write_all(&r.data).unwrap();
            let payload = enc.finish().unwrap();
            let mut h = Vec::new();
            h.extend_from_slice(&u32b(0xCAFE_FAFA));
            h.extend_from_slice(&u64b(payload.len() as u64));
            h.extend_from_slice(&u64b(r.data.len() as u64));
            h.extend_from_slice(&u32b(zip_name as u32));
            h.extend_from_slice(&u32b(0));
            h.push(1);
            h.extend_from_slice(&payload);
            let n = h.len() as u64;
            (h, n)
        } else {
            (r.data.clone(), 0)
        };
        content.extend_from_slice(&stored);
        location_offsets.push(locations.len() as u32);
        let attr = |kind: u8, value: u64, locations: &mut Vec<u8>| {
            let bytes = value.to_be_bytes();
            let skip = bytes.iter().take_while(|&&b| b == 0).count().min(7);
            let len = 8 - skip;
            locations.push((kind << 3) | (len as u8 - 1));
            locations.extend_from_slice(&bytes[skip..]);
        };
        let m = intern(r.module, &mut strings);
        let p = intern(r.parent, &mut strings);
        let b = intern(r.base, &mut strings);
        let e = intern(r.ext, &mut strings);
        attr(1, m, &mut locations);
        attr(2, p, &mut locations);
        attr(3, b, &mut locations);
        attr(4, e, &mut locations);
        attr(5, offset, &mut locations);
        attr(6, compressed, &mut locations);
        attr(7, r.data.len() as u64, &mut locations);
        if r.preview_flags {
            attr(8, 1, &mut locations);
        }
        locations.push(0);
        let mut full = String::new();
        if !r.module.is_empty() {
            full = format!("/{}/", r.module);
        }
        if !r.parent.is_empty() {
            full.push_str(r.parent);
            full.push('/');
        }
        full.push_str(r.base);
        if !r.ext.is_empty() {
            full.push('.');
            full.push_str(r.ext);
        }
        names.push(full);
    }
    // Perfect hash: singleton buckets point straight at a free slot (-1 - index), collisions
    // get a seed that spreads them over free slots.
    let len = names.len();
    let mut redirect = vec![0i32; len];
    let mut order: Vec<Option<usize>> = vec![None; len]; // table slot -> resource
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); len];
    for (i, n) in names.iter().enumerate() {
        buckets[(hash_code(n, 0x0100_0193) as usize) % len].push(i);
    }
    let mut by_size: Vec<usize> = (0..len).collect();
    by_size.sort_by_key(|&b| std::cmp::Reverse(buckets[b].len()));
    for b in by_size {
        let members = &buckets[b];
        if members.len() > 1 {
            let seed = (1..100_000)
                .find(|&s| {
                    let slots: Vec<usize> = members
                        .iter()
                        .map(|&m| (hash_code(&names[m], s) as usize) % len)
                        .collect();
                    let mut uniq = slots.clone();
                    uniq.sort_unstable();
                    uniq.dedup();
                    uniq.len() == slots.len() && slots.iter().all(|&x| order[x].is_none())
                })
                .unwrap();
            for &m in members {
                order[(hash_code(&names[m], seed) as usize) % len] = Some(m);
            }
            redirect[b] = seed;
        } else if let [m] = members[..] {
            let slot = order.iter().position(Option::is_none).unwrap();
            order[slot] = Some(m);
            redirect[b] = -1 - slot as i32;
        }
    }
    let mut out = Vec::new();
    for v in [
        0xCAFE_DADA,
        (1u32 << 16) | u32::from(minor),
        0,
        len as u32,
        len as u32,
        locations.len() as u32,
        strings.len() as u32,
    ] {
        out.extend_from_slice(&u32b(v));
    }
    for r in &redirect {
        out.extend_from_slice(&u32b(*r as u32));
    }
    for slot in &order {
        out.extend_from_slice(&u32b(location_offsets[slot.unwrap()]));
    }
    out.extend_from_slice(&locations);
    out.extend_from_slice(&strings);
    out.extend_from_slice(&content);
    std::fs::write(path, out).unwrap();
}

fn minimal_class() -> Vec<u8> {
    // The fixture jar's smallest class is good enough: read it from there.
    let jar = Path::new(env!("CARGO_MANIFEST_DIR")).join("oracle/fixture/fixture.jar");
    let f = std::fs::File::open(jar).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut e = z.by_name("fixture/Versioned.class").unwrap();
    let mut b = Vec::new();
    std::io::Read::read_to_end(&mut e, &mut b).unwrap();
    b
}

fn sample(class: &[u8]) -> Vec<Res> {
    vec![
        Res {
            module: "java.base",
            parent: "fixture",
            base: "Versioned",
            ext: "class",
            data: class.to_vec(),
            compress: false,
            preview_flags: false,
        },
        Res {
            module: "java.base",
            parent: "a/b",
            base: "Packed",
            ext: "class",
            data: class.to_vec(),
            compress: true,
            preview_flags: true,
        },
        Res {
            module: "java.base",
            parent: "",
            base: "module-info",
            ext: "class",
            data: vec![1, 2, 3],
            compress: false,
            preview_flags: false,
        },
        Res {
            module: "java.base",
            parent: "META-INF/preview/x",
            base: "Y",
            ext: "class",
            data: vec![9],
            compress: false,
            preview_flags: false,
        },
        Res {
            module: "packages",
            parent: "java.lang",
            base: "java.base",
            ext: "",
            data: vec![0, 0, 0, 0, 0, 0, 0, 0],
            compress: false,
            preview_flags: false,
        },
        Res {
            module: "",
            parent: "",
            base: "top",
            ext: "txt",
            data: b"hello".to_vec(),
            compress: true,
            preview_flags: false,
        },
    ]
}

#[test]
fn synthetic_images_both_byte_orders_and_versions() {
    let dir = temp_dir("jimage");
    let class = minimal_class();
    for (big, minor) in [(false, 0), (true, 0), (false, 1), (true, 1)] {
        let path = dir.join(format!("modules-{big}-{minor}"));
        write_jimage(&path, big, minor, &sample(&class));
        let image = JImage::open(&path).unwrap();
        assert_eq!(image.version(), (1, minor));
        for loc in image.locations().unwrap() {
            assert_eq!(image.find(&loc.full_name()).unwrap().as_ref(), Some(&loc));
        }
        let packed = image.find("/java.base/a/b/Packed.class").unwrap().unwrap();
        assert!(packed.compressed > 0);
        assert_eq!(image.read(&packed).unwrap(), class);
        let top = image.find("top.txt").unwrap().unwrap();
        assert_eq!(image.read(&top).unwrap(), b"hello");
        assert!(
            image
                .find("/java.base/a/b/Missing.class")
                .unwrap()
                .is_none()
        );

        let modules = ModulesImage::open(&path).unwrap();
        let mut paths: Vec<&str> = modules.class_entries().map(|(_, p)| p).collect();
        paths.sort_unstable();
        assert_eq!(paths, ["a/b/Packed.class", "fixture/Versioned.class"]);
        assert_eq!(modules.module_names().collect::<Vec<_>>(), ["java.base"]);
    }
}

#[test]
fn rejects_non_images() {
    let dir = temp_dir("bad");
    let p = dir.join("modules");
    std::fs::write(&p, [0u8; 64]).unwrap();
    assert!(JImage::open(&p).is_err());
}

/// A fake JDK home: `bin/java`, `lib/modules` and `release`.
fn fake_jdk(root: &Path, version: &str) -> PathBuf {
    let home = root.join(format!("jdk-{version}"));
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::create_dir_all(home.join("lib")).unwrap();
    std::fs::write(
        home.join("bin")
            .join(if cfg!(windows) { "java.exe" } else { "java" }),
        b"",
    )
    .unwrap();
    std::fs::write(home.join("lib/modules"), b"").unwrap();
    std::fs::write(
        home.join("release"),
        format!("JAVA_VERSION=\"{version}\"\n"),
    )
    .unwrap();
    home
}

#[test]
fn discovery_order() {
    let root = temp_dir("discovery");
    let a = fake_jdk(&root, "21.0.13.1");
    let b = fake_jdk(&root, "25.0.1");
    let missing = root.join("missing");

    let (j, s) = find_jdk_with(Some(&a), Some(b.as_os_str()), None).unwrap();
    assert_eq!(
        (j.home.as_path(), j.feature_version, s),
        (a.as_path(), 21, JdkSource::Setting)
    );
    assert!(matches!(j.layout, JdkLayout::Modules(_)));
    // An unusable setting gets no fallback (findJava.ts).
    assert!(find_jdk_with(Some(&missing), Some(b.as_os_str()), None).is_none());
    let (j, s) = find_jdk_with(None, Some(b.as_os_str()), None).unwrap();
    assert_eq!((j.feature_version, s), (25, JdkSource::JavaHome));
    // An unusable JAVA_HOME falls through to PATH.
    let path = std::env::join_paths([missing.clone(), b.join("bin")]).unwrap();
    let (j, s) = find_jdk_with(None, Some(missing.as_os_str()), Some(&path)).unwrap();
    assert_eq!((j.home.as_path(), s), (b.as_path(), JdkSource::Path));

    #[cfg(unix)]
    {
        // `java` on PATH is a chain of symlinks, as with /usr/bin/java -> /etc/alternatives.
        let bin = root.join("usr-bin");
        let alt = root.join("alternatives");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&alt).unwrap();
        std::os::unix::fs::symlink(a.join("bin/java"), alt.join("java")).unwrap();
        std::os::unix::fs::symlink(alt.join("java"), bin.join("java")).unwrap();
        let path = std::env::join_paths([bin]).unwrap();
        let (j, s) = find_jdk_with(None, None, Some(&path)).unwrap();
        assert_eq!(
            (j.home, s),
            (std::fs::canonicalize(&a).unwrap(), JdkSource::Path)
        );
    }

    // JDK 8: jre/lib/rt.jar, version from `1.8.0_x`.
    let j8 = root.join("jdk8");
    std::fs::create_dir_all(j8.join("bin")).unwrap();
    std::fs::create_dir_all(j8.join("jre/lib")).unwrap();
    std::fs::write(
        j8.join("bin")
            .join(if cfg!(windows) { "java.exe" } else { "java" }),
        b"",
    )
    .unwrap();
    std::fs::write(j8.join("jre/lib/rt.jar"), b"").unwrap();
    std::fs::write(j8.join("release"), "JAVA_VERSION=\"1.8.0_452\"\n").unwrap();
    let j = jdk_at(&j8).unwrap();
    assert_eq!(j.feature_version, 8);
    assert!(matches!(j.layout, JdkLayout::RtJar(_)));
    // A folder without a class store is not a JDK.
    let empty = root.join("empty");
    std::fs::create_dir_all(empty.join("bin")).unwrap();
    std::fs::write(
        empty
            .join("bin")
            .join(if cfg!(windows) { "java.exe" } else { "java" }),
        b"",
    )
    .unwrap();
    assert!(jdk_at(&empty).is_none());
}

#[test]
fn classpath_setting_expansion() {
    let root = temp_dir("cpsetting");
    let lib = root.join("lib");
    std::fs::create_dir_all(lib.join("nested")).unwrap();
    std::fs::create_dir_all(lib.join("dir.jar")).unwrap();
    for f in ["b.jar", "a.jar", "readme.txt", "nested/c.jar"] {
        std::fs::write(lib.join(f), b"").unwrap();
    }
    let single = root.join("single.jar");
    std::fs::write(&single, b"").unwrap();
    let s = |p: &Path| p.display().to_string();
    let got = expand_classpath_setting(&[
        s(&lib),
        format!("{}*", s(&lib)),
        s(&single),
        format!("{}*", s(&single)),
        s(&root.join("missing.jar")),
        s(&lib.join("readme.txt")),
    ]);
    assert_eq!(
        got,
        vec![
            lib.join("a.jar"),
            lib.join("b.jar"),
            lib.join("a.jar"),
            lib.join("b.jar"),
            single
        ]
    );
}
