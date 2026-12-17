//! Parser for generic signatures (JVMS 4.7.9.1): the `Signature` attribute of classes, fields
//! and methods. cafebabe hands these over as raw strings (ADR-013).

use std::fmt;

/// A parse failure, with the signature and the byte offset where it stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureError {
    pub signature: String,
    pub offset: usize,
}

impl fmt::Display for SignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "malformed signature {:?} at byte {}",
            self.signature, self.offset
        )
    }
}

impl std::error::Error for SignatureError {}

/// A primitive type, `BaseType` in the grammar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BaseType {
    Byte,
    Char,
    Double,
    Float,
    Int,
    Long,
    Short,
    Boolean,
}

impl BaseType {
    pub fn from_code(c: u8) -> Option<BaseType> {
        Some(match c {
            b'B' => BaseType::Byte,
            b'C' => BaseType::Char,
            b'D' => BaseType::Double,
            b'F' => BaseType::Float,
            b'I' => BaseType::Int,
            b'J' => BaseType::Long,
            b'S' => BaseType::Short,
            b'Z' => BaseType::Boolean,
            _ => return None,
        })
    }

    /// The descriptor letter (`I` for int).
    pub fn code(self) -> char {
        match self {
            BaseType::Byte => 'B',
            BaseType::Char => 'C',
            BaseType::Double => 'D',
            BaseType::Float => 'F',
            BaseType::Int => 'I',
            BaseType::Long => 'J',
            BaseType::Short => 'S',
            BaseType::Boolean => 'Z',
        }
    }

    /// The Java keyword (`int`).
    pub fn keyword(self) -> &'static str {
        match self {
            BaseType::Byte => "byte",
            BaseType::Char => "char",
            BaseType::Double => "double",
            BaseType::Float => "float",
            BaseType::Int => "int",
            BaseType::Long => "long",
            BaseType::Short => "short",
            BaseType::Boolean => "boolean",
        }
    }
}

/// A Java type as a signature writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeSig {
    Base(BaseType),
    Class(ClassTypeSig),
    /// A type variable, by name (`T`).
    TypeVar(String),
    Array(Box<TypeSig>),
}

/// `Lpkg/Outer<A>.Inner<B>;`: one segment per simple class type, each with its type arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassTypeSig {
    /// Package in internal form with a trailing slash (`java/util/`), empty for none.
    pub package: String,
    pub segments: Vec<ClassSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassSegment {
    pub name: String,
    pub args: Vec<TypeArg>,
}

impl ClassTypeSig {
    /// The binary name in dotted form, nested classes joined with `$` (`java.util.Map$Entry`),
    /// as Groovy's TypeSignatureParser builds it.
    pub fn binary_name(&self) -> String {
        let mut s = self.package.replace('/', ".");
        for (i, seg) in self.segments.iter().enumerate() {
            if i > 0 {
                s.push('$');
            }
            s.push_str(&seg.name);
        }
        s
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeArg {
    /// `*`
    Any,
    /// `+T`: `? extends T`
    Extends(TypeSig),
    /// `-T`: `? super T`
    Super(TypeSig),
    Exact(TypeSig),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeParam {
    pub name: String,
    pub class_bound: Option<TypeSig>,
    pub interface_bounds: Vec<TypeSig>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassSignature {
    pub type_params: Vec<TypeParam>,
    pub superclass: ClassTypeSig,
    pub interfaces: Vec<ClassTypeSig>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodSignature {
    pub type_params: Vec<TypeParam>,
    pub params: Vec<TypeSig>,
    /// `None` for `V`.
    pub ret: Option<TypeSig>,
    pub throws: Vec<TypeSig>,
}

struct Parser<'a> {
    s: &'a str,
    b: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Parser {
            s,
            b: s.as_bytes(),
            pos: 0,
        }
    }

    fn err<T>(&self) -> Result<T, SignatureError> {
        Err(SignatureError {
            signature: self.s.to_string(),
            offset: self.pos,
        })
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: u8) -> Result<(), SignatureError> {
        if self.eat(c) { Ok(()) } else { self.err() }
    }

    fn end(&self) -> Result<(), SignatureError> {
        if self.pos == self.b.len() {
            Ok(())
        } else {
            self.err()
        }
    }

    /// An identifier ends at any of `. ; [ / < > :` (JVMS 4.7.9.1).
    fn identifier(&mut self) -> Result<String, SignatureError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if matches!(c, b'.' | b';' | b'[' | b'/' | b'<' | b'>' | b':') {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return self.err();
        }
        Ok(self.s[start..self.pos].to_string())
    }

    fn type_params(&mut self) -> Result<Vec<TypeParam>, SignatureError> {
        let mut out = Vec::new();
        if !self.eat(b'<') {
            return Ok(out);
        }
        loop {
            let name = self.identifier()?;
            self.expect(b':')?;
            let class_bound = match self.peek() {
                Some(b'L' | b'T' | b'[') => Some(self.reference_type()?),
                _ => None,
            };
            let mut interface_bounds = Vec::new();
            while self.eat(b':') {
                interface_bounds.push(self.reference_type()?);
            }
            out.push(TypeParam {
                name,
                class_bound,
                interface_bounds,
            });
            if self.eat(b'>') {
                break;
            }
            if self.peek().is_none() {
                return self.err();
            }
        }
        if out.is_empty() {
            return self.err();
        }
        Ok(out)
    }

    fn reference_type(&mut self) -> Result<TypeSig, SignatureError> {
        match self.peek() {
            Some(b'L') => Ok(TypeSig::Class(self.class_type()?)),
            Some(b'T') => {
                self.pos += 1;
                let name = self.identifier()?;
                self.expect(b';')?;
                Ok(TypeSig::TypeVar(name))
            }
            Some(b'[') => {
                self.pos += 1;
                Ok(TypeSig::Array(Box::new(self.java_type()?)))
            }
            _ => self.err(),
        }
    }

    fn java_type(&mut self) -> Result<TypeSig, SignatureError> {
        if let Some(base) = self.peek().and_then(BaseType::from_code) {
            self.pos += 1;
            return Ok(TypeSig::Base(base));
        }
        self.reference_type()
    }

    fn class_type(&mut self) -> Result<ClassTypeSig, SignatureError> {
        self.expect(b'L')?;
        let mut package = String::new();
        let mut name = self.identifier()?;
        while self.eat(b'/') {
            package.push_str(&name);
            package.push('/');
            name = self.identifier()?;
        }
        let mut segments = vec![ClassSegment {
            name,
            args: self.type_args()?,
        }];
        while self.eat(b'.') {
            let name = self.identifier()?;
            segments.push(ClassSegment {
                name,
                args: self.type_args()?,
            });
        }
        self.expect(b';')?;
        Ok(ClassTypeSig { package, segments })
    }

    fn type_args(&mut self) -> Result<Vec<TypeArg>, SignatureError> {
        let mut out = Vec::new();
        if !self.eat(b'<') {
            return Ok(out);
        }
        while !self.eat(b'>') {
            let arg = match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    TypeArg::Any
                }
                Some(b'+') => {
                    self.pos += 1;
                    TypeArg::Extends(self.reference_type()?)
                }
                Some(b'-') => {
                    self.pos += 1;
                    TypeArg::Super(self.reference_type()?)
                }
                Some(_) => TypeArg::Exact(self.reference_type()?),
                None => return self.err(),
            };
            out.push(arg);
        }
        if out.is_empty() {
            return self.err();
        }
        Ok(out)
    }
}

/// Parses a class `Signature` attribute.
pub fn parse_class_signature(s: &str) -> Result<ClassSignature, SignatureError> {
    let mut p = Parser::new(s);
    let type_params = p.type_params()?;
    let superclass = p.class_type()?;
    let mut interfaces = Vec::new();
    while p.peek().is_some() {
        interfaces.push(p.class_type()?);
    }
    p.end()?;
    Ok(ClassSignature {
        type_params,
        superclass,
        interfaces,
    })
}

/// Parses a field `Signature` attribute (a reference type).
pub fn parse_field_signature(s: &str) -> Result<TypeSig, SignatureError> {
    let mut p = Parser::new(s);
    let t = p.reference_type()?;
    p.end()?;
    Ok(t)
}

/// Parses a method `Signature` attribute.
pub fn parse_method_signature(s: &str) -> Result<MethodSignature, SignatureError> {
    let mut p = Parser::new(s);
    let type_params = p.type_params()?;
    p.expect(b'(')?;
    let mut params = Vec::new();
    while !p.eat(b')') {
        params.push(p.java_type()?);
    }
    let ret = if p.eat(b'V') {
        None
    } else {
        Some(p.java_type()?)
    };
    let mut throws = Vec::new();
    while p.eat(b'^') {
        throws.push(p.reference_type()?);
    }
    p.end()?;
    Ok(MethodSignature {
        type_params,
        params,
        ret,
        throws,
    })
}

/// Parses a field descriptor (`[Ljava/lang/String;`) into the same type model.
pub fn parse_descriptor_type(s: &str) -> Result<TypeSig, SignatureError> {
    let mut p = Parser::new(s);
    let t = p.java_type()?;
    p.end()?;
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_signature_with_bounds() {
        let s = "<T:Ljava/lang/Number;>Ljava/util/AbstractList<TT;>;Ljava/lang/Comparable<Lfixture/Generic<TT;>;>;Ljava/io/Serializable;";
        let c = parse_class_signature(s).unwrap();
        assert_eq!(c.type_params.len(), 1);
        assert_eq!(c.type_params[0].name, "T");
        assert_eq!(c.superclass.binary_name(), "java.util.AbstractList");
        assert_eq!(c.interfaces.len(), 2);
        assert_eq!(c.interfaces[0].binary_name(), "java.lang.Comparable");
    }

    #[test]
    fn interface_only_bound() {
        let s = "<K::Ljava/lang/Comparable<TK;>;V:Ljava/lang/Object;>Ljava/lang/Object;";
        let c = parse_class_signature(s).unwrap();
        assert_eq!(c.type_params[0].class_bound, None);
        assert_eq!(c.type_params[0].interface_bounds.len(), 1);
    }

    #[test]
    fn method_signature_with_wildcards_and_throws() {
        let s = "<U:Ljava/lang/Object;>(Ljava/util/function/Function<-TT;+TU;>;[[I*)TU;^Ljava/io/IOException;^TX;";
        // `*` is not a JavaTypeSignature, so this must fail.
        assert!(parse_method_signature(s).is_err());
        let s = "<U:Ljava/lang/Object;>(Ljava/util/function/Function<-TT;+TU;>;[[I)TU;^Ljava/io/IOException;^TX;";
        let m = parse_method_signature(s).unwrap();
        assert_eq!(m.params.len(), 2);
        assert_eq!(m.ret, Some(TypeSig::TypeVar("U".into())));
        assert_eq!(m.throws.len(), 2);
    }

    #[test]
    fn inner_class_type() {
        let t = parse_field_signature("Ljava/util/Map<TK;TV;>.Entry<TK;TV;>;").unwrap();
        match t {
            TypeSig::Class(c) => assert_eq!(c.binary_name(), "java.util.Map$Entry"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn void_and_unbounded_wildcard() {
        let m = parse_method_signature("(Ljava/util/List<*>;)V").unwrap();
        assert_eq!(m.ret, None);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_field_signature("Ljava/lang/String").is_err());
        assert!(parse_field_signature("I").is_err());
        assert!(parse_method_signature("(I)VX").is_err());
        assert!(parse_class_signature("<>Ljava/lang/Object;").is_err());
    }
}
