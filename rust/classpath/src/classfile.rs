//! The class-file facts this crate keeps, read with `cafebabe` (ADR-013).
//!
//! Only what the providers use (research/class-files.md 1.3) plus what is needed to reproduce
//! how Groovy 4.0.26 turns a class file into a ClassNode (ASM pseudo flags, InnerClasses flags,
//! raw generic signatures, MethodParameters).

use std::borrow::Cow;

use cafebabe::attributes::{AttributeData, AttributeInfo};
use cafebabe::bytecode::Opcode;
use cafebabe::constant_pool::{LiteralConstant, Loadable};
use cafebabe::descriptors::{FieldDescriptor, FieldType, ReturnDescriptor};
use cafebabe::{ParseOptions, parse_class_with_options};

use crate::Error;
use crate::signature::{BaseType, ClassSegment, ClassTypeSig, TypeSig};

/// ASM's pseudo access flag for a `Record` attribute (Opcodes.ACC_RECORD).
pub const ACC_RECORD: u32 = 0x1_0000;
/// ASM's pseudo access flag for a `Deprecated` attribute (Opcodes.ACC_DEPRECATED).
pub const ACC_DEPRECATED: u32 = 0x2_0000;
pub const ACC_PUBLIC: u32 = 0x0001;
pub const ACC_PRIVATE: u32 = 0x0002;
pub const ACC_PROTECTED: u32 = 0x0004;
pub const ACC_STATIC: u32 = 0x0008;
pub const ACC_FINAL: u32 = 0x0010;
pub const ACC_SUPER: u32 = 0x0020;
pub const ACC_INTERFACE: u32 = 0x0200;
pub const ACC_ABSTRACT: u32 = 0x0400;
pub const ACC_SYNTHETIC: u32 = 0x1000;
pub const ACC_ANNOTATION: u32 = 0x2000;
pub const ACC_ENUM: u32 = 0x4000;
pub const ACC_MODULE: u32 = 0x8000;

/// Attribute flags that ASM folds into access flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarkerAttributes {
    pub deprecated: bool,
    pub synthetic: bool,
}

impl MarkerAttributes {
    /// The access flags as ASM reports them: raw flags plus ACC_SYNTHETIC / ACC_DEPRECATED.
    pub fn asm_flags(self, raw: u16) -> u32 {
        let mut f = u32::from(raw);
        if self.synthetic {
            f |= ACC_SYNTHETIC;
        }
        if self.deprecated {
            f |= ACC_DEPRECATED;
        }
        f
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassFile {
    pub major_version: u16,
    /// Binary name, dotted, nested classes with `$` (`java.util.Map$Entry`).
    pub name: String,
    /// `access_flags` of the class file as written.
    pub access_flags: u16,
    /// Flags of this class's own entry in its InnerClasses attribute (nested classes).
    pub inner_access_flags: Option<u16>,
    pub markers: MarkerAttributes,
    /// Has a `Record` attribute.
    pub is_record: bool,
    pub super_name: Option<String>,
    pub interfaces: Vec<String>,
    /// Raw class `Signature`.
    pub signature: Option<String>,
    pub fields: Vec<Field>,
    pub methods: Vec<Method>,
    /// The `Module` attribute of a `module-info.class`.
    pub module: Option<ModuleInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub access_flags: u16,
    pub markers: MarkerAttributes,
    pub descriptor: TypeSig,
    pub signature: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Method {
    pub name: String,
    pub access_flags: u16,
    pub markers: MarkerAttributes,
    pub params: Vec<TypeSig>,
    /// `None` for void.
    pub ret: Option<TypeSig>,
    pub signature: Option<String>,
    /// `MethodParameters` names in order (`None` for an entry without a name); `None` when the
    /// attribute is absent.
    pub parameter_names: Option<Vec<Option<String>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModuleInfo {
    pub name: String,
    /// (module, requires flags)
    pub requires: Vec<(String, u16)>,
    /// (package in dotted form, target modules; empty = unqualified)
    pub exports: Vec<(String, Vec<String>)>,
    pub uses: Vec<String>,
    /// (service, implementations)
    pub provides: Vec<(String, Vec<String>)>,
    /// `ModuleResolution` has DO_NOT_RESOLVE_BY_DEFAULT (incubator and tool modules).
    pub do_not_resolve_by_default: bool,
}

/// `requires static`
pub const REQUIRES_STATIC_PHASE: u16 = 0x0040;

fn dotted(s: &str) -> String {
    s.replace('/', ".")
}

fn markers(attrs: &[AttributeInfo<'_>]) -> MarkerAttributes {
    let mut m = MarkerAttributes::default();
    for a in attrs {
        match a.data {
            AttributeData::Deprecated => m.deprecated = true,
            AttributeData::Synthetic => m.synthetic = true,
            _ => {}
        }
    }
    m
}

fn signature(attrs: &[AttributeInfo<'_>]) -> Option<String> {
    attrs.iter().find_map(|a| match &a.data {
        AttributeData::Signature(s) => Some(s.to_string()),
        _ => None,
    })
}

fn field_type(d: &FieldDescriptor<'_>) -> TypeSig {
    let mut t = match &d.field_type {
        FieldType::Byte => TypeSig::Base(BaseType::Byte),
        FieldType::Char => TypeSig::Base(BaseType::Char),
        FieldType::Double => TypeSig::Base(BaseType::Double),
        FieldType::Float => TypeSig::Base(BaseType::Float),
        FieldType::Integer => TypeSig::Base(BaseType::Int),
        FieldType::Long => TypeSig::Base(BaseType::Long),
        FieldType::Short => TypeSig::Base(BaseType::Short),
        FieldType::Boolean => TypeSig::Base(BaseType::Boolean),
        FieldType::Object(name) => TypeSig::Class(plain_class(name)),
    };
    for _ in 0..d.dimensions {
        t = TypeSig::Array(Box::new(t));
    }
    t
}

/// A descriptor class name as a one-segment class type (`java/util/Map$Entry`).
pub fn plain_class(internal: &str) -> ClassTypeSig {
    let (package, name) = match internal.rfind('/') {
        Some(i) => (&internal[..=i], &internal[i + 1..]),
        None => ("", internal),
    };
    ClassTypeSig {
        package: package.to_string(),
        segments: vec![ClassSegment {
            name: name.to_string(),
            args: Vec::new(),
        }],
    }
}

fn module_info(attrs: &[AttributeInfo<'_>]) -> Option<ModuleInfo> {
    let mut info: Option<ModuleInfo> = None;
    let mut dnrbd = false;
    for a in attrs {
        match &a.data {
            AttributeData::Module(m) => {
                info = Some(ModuleInfo {
                    name: m.name.to_string(),
                    requires: m
                        .requires
                        .iter()
                        .map(|r| (r.name.to_string(), r.flags.bits()))
                        .collect(),
                    exports: m
                        .exports
                        .iter()
                        .map(|e| {
                            (
                                dotted(&e.package_name),
                                e.exports_to.iter().map(|t| t.to_string()).collect(),
                            )
                        })
                        .collect(),
                    uses: m.uses.iter().map(|u| dotted(u)).collect(),
                    provides: m
                        .provides
                        .iter()
                        .map(|p| {
                            (
                                dotted(&p.service_interface_name),
                                p.provides_with.iter().map(|w| dotted(w)).collect(),
                            )
                        })
                        .collect(),
                    do_not_resolve_by_default: false,
                });
            }
            AttributeData::Other([hi, lo, ..]) if a.name == "ModuleResolution" => {
                dnrbd = (u16::from_be_bytes([*hi, *lo]) & 0x0001) != 0;
            }
            _ => {}
        }
    }
    info.map(|mut m| {
        m.do_not_resolve_by_default = dnrbd;
        m
    })
}

fn parse_error(e: cafebabe::ParseError) -> Error {
    Error::ClassFormat(e.to_string())
}

/// Reads the facts of one class file.
///
/// cafebabe 0.9.0 rejects a dynamic constant used as a bootstrap method argument (javac 25
/// emits these for pattern switches over enum constants, e.g. in `jdk.jpackage`). The
/// BootstrapMethods attribute is not one of the facts kept here, so on a parse error the class
/// is read again with every bootstrap argument pointing at its method handle instead.
pub fn read_class(bytes: &[u8]) -> Result<ClassFile, Error> {
    match read_class_unpatched(bytes) {
        Ok(c) => Ok(c),
        Err(e) => match neutralize_bootstrap_arguments(bytes) {
            Some(patched) => read_class_unpatched(&patched).map_err(|_| e),
            None => Err(e),
        },
    }
}

/// Rewrites the arguments of every bootstrap method to the bootstrap method's own handle
/// (a valid loadable constant), leaving the layout unchanged. `None` if the class has no
/// BootstrapMethods attribute or cannot be walked.
pub fn neutralize_bootstrap_arguments(bytes: &[u8]) -> Option<Vec<u8>> {
    let u2 = |i: usize| -> Option<usize> {
        Some(usize::from(u16::from_be_bytes([
            *bytes.get(i)?,
            *bytes.get(i + 1)?,
        ])))
    };
    let u4 = |i: usize| -> Option<usize> {
        usize::try_from(u32::from_be_bytes([
            *bytes.get(i)?,
            *bytes.get(i + 1)?,
            *bytes.get(i + 2)?,
            *bytes.get(i + 3)?,
        ]))
        .ok()
    };
    let count = u2(8)?;
    let mut utf8: Vec<Option<(usize, usize)>> = vec![None; count];
    let mut pos = 10;
    let mut i = 1;
    while i < count {
        let tag = *bytes.get(pos)?;
        pos += 1;
        match tag {
            1 => {
                let len = u2(pos)?;
                *utf8.get_mut(i)? = Some((pos + 2, len));
                pos += 2 + len;
            }
            7 | 8 | 16 | 19 | 20 => pos += 2,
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
    pos += 6;
    pos += 2 + 2 * u2(pos)?;
    // fields, then methods
    for _ in 0..2 {
        let n = u2(pos)?;
        pos += 2;
        for _ in 0..n {
            pos += 6;
            let attrs = u2(pos)?;
            pos += 2;
            for _ in 0..attrs {
                pos += 6 + u4(pos + 2)?;
            }
        }
    }
    let attrs = u2(pos)?;
    pos += 2;
    let mut out = bytes.to_vec();
    let mut patched = false;
    for _ in 0..attrs {
        let name = u2(pos)?;
        let len = u4(pos + 2)?;
        let body = pos + 6;
        let (start, nlen) = (*utf8.get(name)?)?;
        if bytes.get(start..start + nlen)? == b"BootstrapMethods" {
            let methods = u2(body)?;
            let mut p = body + 2;
            for _ in 0..methods {
                let handle = [*bytes.get(p)?, *bytes.get(p + 1)?];
                let args = u2(p + 2)?;
                for a in 0..args {
                    let at = p + 4 + 2 * a;
                    out.get_mut(at..at + 2)?.copy_from_slice(&handle);
                }
                p += 4 + 2 * args;
            }
            patched = true;
        }
        pos = body + len;
    }
    patched.then_some(out)
}

fn read_class_unpatched(bytes: &[u8]) -> Result<ClassFile, Error> {
    let mut opts = ParseOptions::default();
    opts.parse_bytecode(false);
    let cf = parse_class_with_options(bytes, &opts).map_err(parse_error)?;
    let this_internal: &str = &cf.this_class;
    let name = dotted(this_internal);

    let mut inner_access_flags = None;
    let mut is_record = false;
    for a in &cf.attributes {
        match &a.data {
            AttributeData::InnerClasses(entries) => {
                // ASM reports every entry; AsmDecompiler keeps the last one naming this class.
                for e in entries {
                    if e.inner_class_info == this_internal {
                        inner_access_flags = Some(e.access_flags.bits());
                    }
                }
            }
            AttributeData::Record(_) => is_record = true,
            _ => {}
        }
    }

    let fields = cf
        .fields
        .iter()
        .map(|f| Field {
            name: f.name.to_string(),
            access_flags: f.access_flags.bits(),
            markers: markers(&f.attributes),
            descriptor: field_type(&f.descriptor),
            signature: signature(&f.attributes),
        })
        .collect();

    let methods = cf
        .methods
        .iter()
        .map(|m| {
            let parameter_names = m.attributes.iter().find_map(|a| match &a.data {
                AttributeData::MethodParameters(ps) => Some(
                    ps.iter()
                        .map(|p| p.name.as_ref().map(Cow::to_string))
                        .collect(),
                ),
                _ => None,
            });
            Method {
                name: m.name.to_string(),
                access_flags: m.access_flags.bits(),
                markers: markers(&m.attributes),
                params: m.descriptor.parameters.iter().map(field_type).collect(),
                ret: match &m.descriptor.return_type {
                    ReturnDescriptor::Void => None,
                    ReturnDescriptor::Return(d) => Some(field_type(d)),
                },
                signature: signature(&m.attributes),
                parameter_names,
            }
        })
        .collect();

    Ok(ClassFile {
        major_version: cf.major_version,
        name,
        access_flags: cf.access_flags.bits(),
        inner_access_flags,
        markers: markers(&cf.attributes),
        is_record,
        super_name: cf.super_class.as_ref().map(|s| dotted(s)),
        interfaces: cf.interfaces.iter().map(|i| dotted(i)).collect(),
        signature: signature(&cf.attributes),
        fields,
        methods,
        module: module_info(&cf.attributes),
    })
}

/// The string constants a class's static initializer loads with `ldc`, grouped by the static
/// field the code stores next (`putstatic`). This reads the module lists that the JDK's
/// generated `jdk.internal.module.ModuleLoaderMap$Modules` keeps as `Set.of("java.base", ...)`.
pub fn static_string_sets(bytes: &[u8]) -> Result<Vec<(String, Vec<String>)>, Error> {
    let cf = parse_class_with_options(bytes, &ParseOptions::default()).map_err(parse_error)?;
    let mut out = Vec::new();
    let mut pending = Vec::new();
    for m in cf.methods.iter().filter(|m| m.name == "<clinit>") {
        for a in &m.attributes {
            if let AttributeData::Code(code) = &a.data
                && let Some(bc) = &code.bytecode
            {
                for (_, op) in &bc.opcodes {
                    match op {
                        Opcode::Ldc(Loadable::LiteralConstant(LiteralConstant::String(s)))
                        | Opcode::LdcW(Loadable::LiteralConstant(LiteralConstant::String(s))) => {
                            pending.push(s.to_string());
                        }
                        Opcode::Putstatic(field) => {
                            out.push((
                                field.name_and_type.name.to_string(),
                                std::mem::take(&mut pending),
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(out)
}
