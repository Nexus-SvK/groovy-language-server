//! Reader for the JDK 9+ `lib/modules` jimage (ADR-008).
//!
//! Format from OpenJDK `imageFile.hpp` and `jdk.internal.jimage` (research/class-files.md 4.1):
//! a header of seven u32 in the platform's byte order (detected from the magic), a redirect
//! table and an offsets table of `table_length` entries, location attribute bytes, a string
//! table, then the resources. Versions 1.0 (JDK 9-26) and 1.1 (JDK 27, adds attribute kind 8)
//! are read; unknown attribute kinds are skipped. Resources compressed with the `zip`
//! decompressor are inflated; `compact-cp` (custom jlink images only) is reported as an error.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::Error;

const MAGIC: u32 = 0xCAFE_DADA;
const HEADER_SIZE: usize = 28;
const HASH_MULTIPLIER: i32 = 0x0100_0193;
const COMPRESSED_MAGIC: u32 = 0xCAFE_FAFA;
const COMPRESSED_HEADER_SIZE: usize = 29;

const ATTRIBUTE_END: u8 = 0;
const ATTRIBUTE_MODULE: u8 = 1;
const ATTRIBUTE_PARENT: u8 = 2;
const ATTRIBUTE_BASE: u8 = 3;
const ATTRIBUTE_EXTENSION: u8 = 4;
const ATTRIBUTE_OFFSET: u8 = 5;
const ATTRIBUTE_COMPRESSED: u8 = 6;
const ATTRIBUTE_UNCOMPRESSED: u8 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteOrder {
    Little,
    Big,
}

/// One resource of the image.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Location {
    pub module: String,
    /// Directory part, `/`-separated (`java/lang`).
    pub parent: String,
    pub base: String,
    pub extension: String,
    pub offset: u64,
    pub compressed: u64,
    pub uncompressed: u64,
}

impl Location {
    /// The path inside the module (`java/lang/String.class`).
    pub fn path_in_module(&self) -> String {
        let mut s = String::new();
        if !self.parent.is_empty() {
            s.push_str(&self.parent);
            s.push('/');
        }
        s.push_str(&self.base);
        if !self.extension.is_empty() {
            s.push('.');
            s.push_str(&self.extension);
        }
        s
    }

    /// The full image name (`/java.base/java/lang/String.class`), as the JDK hashes it.
    pub fn full_name(&self) -> String {
        let mut s = String::new();
        if !self.module.is_empty() {
            s.push('/');
            s.push_str(&self.module);
            s.push('/');
        }
        s.push_str(&self.path_in_module());
        s
    }
}

pub struct JImage {
    path: PathBuf,
    order: ByteOrder,
    major: u16,
    minor: u16,
    table_length: usize,
    /// Header + redirect + offsets + locations + strings.
    index: Vec<u8>,
    redirect_start: usize,
    offsets_start: usize,
    locations_start: usize,
    strings_start: usize,
    index_size: u64,
    file: Mutex<File>,
}

impl std::fmt::Debug for JImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JImage")
            .field("path", &self.path)
            .field("order", &self.order)
            .field("version", &(self.major, self.minor))
            .field("table_length", &self.table_length)
            .finish()
    }
}

fn io_err(path: &Path, e: std::io::Error) -> Error {
    Error::Io(path.to_path_buf(), e.to_string())
}

impl JImage {
    pub fn open(path: &Path) -> Result<JImage, Error> {
        let mut file = File::open(path).map_err(|e| io_err(path, e))?;
        let mut header = [0u8; HEADER_SIZE];
        file.read_exact(&mut header).map_err(|e| io_err(path, e))?;
        let magic_le = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let magic_be = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let order = if magic_le == MAGIC {
            ByteOrder::Little
        } else if magic_be == MAGIC {
            ByteOrder::Big
        } else {
            return Err(Error::Format(
                path.to_path_buf(),
                "not a jimage (bad magic)".into(),
            ));
        };
        let u32_at = |i: usize| -> u32 {
            let b = [
                header[i * 4],
                header[i * 4 + 1],
                header[i * 4 + 2],
                header[i * 4 + 3],
            ];
            match order {
                ByteOrder::Little => u32::from_le_bytes(b),
                ByteOrder::Big => u32::from_be_bytes(b),
            }
        };
        let version = u32_at(1);
        let major = (version >> 16) as u16;
        let minor = (version & 0xFFFF) as u16;
        if major != 1 {
            return Err(Error::Format(
                path.to_path_buf(),
                format!("unsupported jimage version {major}.{minor}"),
            ));
        }
        let table_length = u32_at(4) as usize;
        let locations_size = u32_at(5) as usize;
        let strings_size = u32_at(6) as usize;
        let redirect_start = HEADER_SIZE;
        let offsets_start = redirect_start + table_length * 4;
        let locations_start = offsets_start + table_length * 4;
        let strings_start = locations_start + locations_size;
        let index_size = strings_start + strings_size;
        let mut index = vec![0u8; index_size];
        index[..HEADER_SIZE].copy_from_slice(&header);
        file.read_exact(&mut index[HEADER_SIZE..])
            .map_err(|e| io_err(path, e))?;
        Ok(JImage {
            path: path.to_path_buf(),
            order,
            major,
            minor,
            table_length,
            index,
            redirect_start,
            offsets_start,
            locations_start,
            strings_start,
            index_size: index_size as u64,
            file: Mutex::new(file),
        })
    }

    pub fn byte_order(&self) -> ByteOrder {
        self.order
    }

    pub fn version(&self) -> (u16, u16) {
        (self.major, self.minor)
    }

    pub fn len(&self) -> usize {
        self.table_length
    }

    pub fn is_empty(&self) -> bool {
        self.table_length == 0
    }

    fn u32_at(&self, pos: usize) -> Option<u32> {
        let b: [u8; 4] = self.index.get(pos..pos + 4)?.try_into().ok()?;
        Some(match self.order {
            ByteOrder::Little => u32::from_le_bytes(b),
            ByteOrder::Big => u32::from_be_bytes(b),
        })
    }

    fn string(&self, offset: u64) -> Result<String, Error> {
        let start = self.strings_start + offset as usize;
        let rest = self
            .index
            .get(start..)
            .ok_or_else(|| self.format_err("string offset out of range"))?;
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        Ok(decode_modified_utf8(&rest[..end]))
    }

    fn format_err(&self, msg: &str) -> Error {
        Error::Format(self.path.clone(), msg.to_string())
    }

    /// Decodes the location at table index `i`.
    pub fn location(&self, i: usize) -> Result<Location, Error> {
        let off =
            self.u32_at(self.offsets_start + i * 4)
                .ok_or_else(|| self.format_err("offsets table out of range"))? as usize;
        let mut pos = self.locations_start + off;
        let mut attrs = [0u64; 9];
        loop {
            let Some(&byte) = self.index.get(pos) else {
                return Err(self.format_err("location attributes out of range"));
            };
            let kind = byte >> 3;
            if kind == ATTRIBUTE_END {
                break;
            }
            let length = usize::from(byte & 7) + 1;
            let bytes = self
                .index
                .get(pos + 1..pos + 1 + length)
                .ok_or_else(|| self.format_err("location attribute out of range"))?;
            let value = bytes.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
            if let Some(slot) = attrs.get_mut(usize::from(kind)) {
                *slot = value;
            }
            pos += 1 + length;
        }
        Ok(Location {
            module: self.string(attrs[usize::from(ATTRIBUTE_MODULE)])?,
            parent: self.string(attrs[usize::from(ATTRIBUTE_PARENT)])?,
            base: self.string(attrs[usize::from(ATTRIBUTE_BASE)])?,
            extension: self.string(attrs[usize::from(ATTRIBUTE_EXTENSION)])?,
            offset: attrs[usize::from(ATTRIBUTE_OFFSET)],
            compressed: attrs[usize::from(ATTRIBUTE_COMPRESSED)],
            uncompressed: attrs[usize::from(ATTRIBUTE_UNCOMPRESSED)],
        })
    }

    /// All locations, in table order.
    pub fn locations(&self) -> Result<Vec<Location>, Error> {
        (0..self.table_length).map(|i| self.location(i)).collect()
    }

    /// Finds a resource by full name (`/java.base/java/lang/String.class`) with the image's
    /// perfect hash, as `ImageStringsReader` / `BasicImageReader.findLocation` do.
    pub fn find(&self, name: &str) -> Result<Option<Location>, Error> {
        if self.table_length == 0 {
            return Ok(None);
        }
        let len = self.table_length as i64;
        let slot = i64::from(hash_code(name, HASH_MULTIPLIER)) % len;
        let Some(redirect) = self.u32_at(self.redirect_start + slot as usize * 4) else {
            return Ok(None);
        };
        let redirect = redirect as i32;
        let index = if redirect < 0 {
            i64::from(-1 - redirect)
        } else if redirect > 0 {
            i64::from(hash_code(name, redirect)) % len
        } else {
            return Ok(None);
        };
        let loc = self.location(index as usize)?;
        Ok(if loc.full_name() == name {
            Some(loc)
        } else {
            None
        })
    }

    /// The bytes of a resource, decompressed.
    pub fn read(&self, loc: &Location) -> Result<Vec<u8>, Error> {
        let size = if loc.compressed != 0 {
            loc.compressed
        } else {
            loc.uncompressed
        };
        let mut buf = vec![0u8; size as usize];
        {
            let mut file = self
                .file
                .lock()
                .map_err(|_| self.format_err("image file lock poisoned"))?;
            file.seek(SeekFrom::Start(self.index_size + loc.offset))
                .map_err(|e| io_err(&self.path, e))?;
            file.read_exact(&mut buf)
                .map_err(|e| io_err(&self.path, e))?;
        }
        if loc.compressed == 0 {
            return Ok(buf);
        }
        self.decompress(buf)
    }

    fn decompress(&self, mut data: Vec<u8>) -> Result<Vec<u8>, Error> {
        // Headers can be stacked; each wraps the output of the next decompressor.
        loop {
            if data.len() < COMPRESSED_HEADER_SIZE {
                return Ok(data);
            }
            let rd32 = |b: &[u8]| -> u32 {
                let a = [b[0], b[1], b[2], b[3]];
                match self.order {
                    ByteOrder::Little => u32::from_le_bytes(a),
                    ByteOrder::Big => u32::from_be_bytes(a),
                }
            };
            let rd64 = |b: &[u8]| -> u64 {
                let a = [b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]];
                match self.order {
                    ByteOrder::Little => u64::from_le_bytes(a),
                    ByteOrder::Big => u64::from_be_bytes(a),
                }
            };
            if rd32(&data[0..4]) != COMPRESSED_MAGIC {
                return Ok(data);
            }
            let uncompressed = rd64(&data[12..20]);
            let decompressor = self.string(u64::from(rd32(&data[20..24])))?;
            let payload = &data[COMPRESSED_HEADER_SIZE..];
            data = match decompressor.as_str() {
                "zip" => {
                    let mut out = Vec::with_capacity(uncompressed as usize);
                    flate2::read::ZlibDecoder::new(payload)
                        .read_to_end(&mut out)
                        .map_err(|e| io_err(&self.path, e))?;
                    out
                }
                other => {
                    return Err(
                        self.format_err(&format!("unsupported jimage decompressor {other:?}"))
                    );
                }
            };
        }
    }
}

/// `ImageStringsReader.hashCode`: FNV-style over the modified UTF-8 bytes, masked positive.
pub fn hash_code(s: &str, seed: i32) -> i32 {
    let mut h = seed;
    for b in encode_modified_utf8(s) {
        h = h.wrapping_mul(HASH_MULTIPLIER) ^ i32::from(b);
    }
    h & 0x7FFF_FFFF
}

fn encode_modified_utf8(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for c in s.encode_utf16() {
        match c {
            0x0001..=0x007F => out.push(c as u8),
            0x0000 | 0x0080..=0x07FF => {
                out.push((0xC0 | ((c >> 6) & 0x1F)) as u8);
                out.push((0x80 | (c & 0x3F)) as u8);
            }
            _ => {
                out.push((0xE0 | ((c >> 12) & 0x0F)) as u8);
                out.push((0x80 | ((c >> 6) & 0x3F)) as u8);
                out.push((0x80 | (c & 0x3F)) as u8);
            }
        }
    }
    out
}

fn decode_modified_utf8(b: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    let mut units = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c & 0x80 == 0 {
            units.push(u16::from(c));
            i += 1;
        } else if c & 0xE0 == 0xC0 && i + 1 < b.len() {
            units.push((u16::from(c & 0x1F) << 6) | u16::from(b[i + 1] & 0x3F));
            i += 2;
        } else if i + 2 < b.len() {
            units.push(
                (u16::from(c & 0x0F) << 12)
                    | (u16::from(b[i + 1] & 0x3F) << 6)
                    | u16::from(b[i + 2] & 0x3F),
            );
            i += 3;
        } else {
            break;
        }
    }
    String::from_utf16_lossy(&units)
}

/// Classes of a jimage grouped for lookup: module of each package, from the `.class` resources.
#[derive(Debug)]
pub struct ModulesImage {
    pub image: JImage,
    /// Resource path in module (`java/lang/String.class`) -> location, for `.class` files.
    classes: HashMap<String, Location>,
    /// Module name -> location of its `module-info.class`.
    module_infos: HashMap<String, Location>,
}

impl ModulesImage {
    pub fn open(path: &Path) -> Result<ModulesImage, Error> {
        let image = JImage::open(path)?;
        let mut classes = HashMap::new();
        let mut module_infos = HashMap::new();
        for loc in image.locations()? {
            // `/packages/...` and `/modules/...` entries are directories, not module content.
            if loc.extension != "class"
                || loc.module.is_empty()
                || loc.module == "modules"
                || loc.module == "packages"
            {
                continue;
            }
            // JDK 27 images carry preview variants under META-INF/preview/; Groovy never sees them.
            if loc.parent.starts_with("META-INF/") {
                continue;
            }
            if loc.parent.is_empty() && loc.base == "module-info" {
                module_infos.insert(loc.module.clone(), loc);
                continue;
            }
            classes.insert(loc.path_in_module(), loc);
        }
        Ok(ModulesImage {
            image,
            classes,
            module_infos,
        })
    }

    /// Every class resource: (module, path in module).
    pub fn class_entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.classes
            .iter()
            .map(|(p, l)| (l.module.as_str(), p.as_str()))
    }

    /// The location of `java/lang/String.class`, whatever module holds it.
    pub fn class_location(&self, path: &str) -> Option<&Location> {
        self.classes.get(path)
    }

    /// Module names with a `module-info.class`.
    pub fn module_names(&self) -> impl Iterator<Item = &str> {
        self.module_infos.keys().map(String::as_str)
    }

    pub fn read_module_info(&self, module: &str) -> Result<Option<Vec<u8>>, Error> {
        match self.module_infos.get(module) {
            Some(loc) => Ok(Some(self.image.read(loc)?)),
            None => Ok(None),
        }
    }

    pub fn read_class(&self, path: &str) -> Result<Option<(String, Vec<u8>)>, Error> {
        match self.classes.get(path) {
            Some(loc) => Ok(Some((loc.module.clone(), self.image.read(loc)?))),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modified_utf8_round_trip() {
        for s in ["", "abc", "\u{0}", "é", "\u{20AC}", "\u{1F600}"] {
            assert_eq!(decode_modified_utf8(&encode_modified_utf8(s)), s);
        }
        assert_eq!(encode_modified_utf8("\u{0}"), vec![0xC0, 0x80]);
    }

    #[test]
    fn hash_is_positive() {
        assert!(hash_code("/java.base/java/lang/String.class", HASH_MULTIPLIER) >= 0);
    }
}
