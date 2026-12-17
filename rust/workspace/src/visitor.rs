//! `ASTNodeVisitor`'s node index per URI. Visiting some URIs replaces only their nodes; the
//! others keep the nodes of the compile that last visited them.

use serde_json::Value;

/// A node as the visitor indexed it.
#[derive(Debug, Clone)]
pub struct Node {
    pub kind: String,
    pub name: Option<String>,
    pub line: i64,
    pub column: i64,
    pub last_line: i64,
    pub last_column: i64,
    /// The parent's index in the same list; `Err(kind)` for a parent the visitor did not index.
    pub parent: Option<Result<usize, String>>,
    pub modifiers: i64,
    /// What the resolver knows of the node (types, accessed variable, ...).
    pub facts: Facts,
}

/// A node's facts, read once from the resolver's dump. Every field is absent when the resolver
/// gave none; names follow the dump's keys.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// The expression's type (`type`).
    pub ty: Option<String>,
    pub origin_type: Option<String>,
    pub return_type: Option<String>,
    pub param_type: Option<String>,
    pub default_type: Option<String>,
    /// A class's superclass and its interfaces, comma-separated (`super`, `interfaces`).
    pub super_class: Option<String>,
    pub interfaces: Option<String>,
    pub resolved: Option<String>,
    pub unresolved_name: Option<String>,
    pub import_type: Option<String>,
    pub class_name: Option<String>,
    pub doc: Option<String>,
    pub special: Option<String>,
    pub scope: Option<String>,
    pub package: Option<String>,
    pub dynamic: bool,
    pub unmodelled: bool,
    pub synthetic_public: bool,
    pub implicit_it: bool,
    pub has_default: Option<bool>,
    pub type_span: Option<Vec<i64>>,
    pub package_span: Option<Vec<i64>>,
    /// The first index of the same node, when the visitor indexed it again.
    pub dup: Option<usize>,
    pub initial: Initial,
    /// The variable a `VariableExpression` is bound to (`kind name`).
    pub accessed: Option<String>,
    pub accessed_span: Option<Vec<i64>>,
    pub accessed_class: Option<String>,
    pub accessed_has_default: Option<bool>,
    pub accessed_default_type: Option<String>,
    /// A source class's `getFields()` and `getMethods()`; `None` when an entry has no name.
    pub fields: Option<Vec<Member>>,
    pub methods: Option<Vec<Member>>,
}

/// A field's or property's initial value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Initial {
    #[default]
    None,
    /// Its index in the same file.
    Index(usize),
    /// A value the visitor did not index.
    Unindexed,
}

/// A member of a source class's `getFields()` or `getMethods()`.
#[derive(Debug, Clone)]
pub struct Member {
    pub name: String,
    pub is_static: bool,
    pub doc: Option<String>,
}

impl Facts {
    fn from_dump(v: &Value) -> Facts {
        let s = |k: &str| v[k].as_str().map(str::to_owned);
        let yes = |k: &str| v[k].as_bool() == Some(true);
        let span = |k: &str| {
            v[k].as_array()
                .map(|a| a.iter().filter_map(Value::as_i64).collect())
        };
        let members = |k: &str| -> Option<Vec<Member>> {
            v[k].as_array()?
                .iter()
                .map(|m| {
                    Some(Member {
                        name: m["name"].as_str()?.to_owned(),
                        is_static: m["static"].as_bool() == Some(true),
                        doc: m["doc"].as_str().map(str::to_owned),
                    })
                })
                .collect()
        };
        let initial = match &v["initial"] {
            Value::Null => Initial::None,
            Value::Number(i) => i
                .as_u64()
                .map_or(Initial::Unindexed, |i| Initial::Index(i as usize)),
            _ => Initial::Unindexed,
        };
        Facts {
            ty: s("type"),
            origin_type: s("originType"),
            return_type: s("returnType"),
            param_type: s("paramType"),
            default_type: s("defaultType"),
            super_class: s("super"),
            interfaces: s("interfaces"),
            resolved: s("resolved"),
            unresolved_name: s("unresolvedName"),
            import_type: s("importType"),
            class_name: s("className"),
            doc: s("doc"),
            special: s("special"),
            scope: s("scope"),
            package: s("package"),
            dynamic: yes("dynamic"),
            unmodelled: yes("unmodelled"),
            synthetic_public: yes("syntheticPublic"),
            implicit_it: yes("implicitIt"),
            has_default: v["hasDefault"].as_bool(),
            type_span: span("typeSpan"),
            package_span: span("packageSpan"),
            dup: v["dup"].as_u64().map(|i| i as usize),
            initial,
            accessed: s("accessed"),
            accessed_span: span("accessedSpan"),
            accessed_class: s("accessedClass"),
            accessed_has_default: v["accessedHasDefault"].as_bool(),
            accessed_default_type: s("accessedDefaultType"),
            fields: members("fields"),
            methods: members("methods"),
        }
    }
}

impl Node {
    fn from_dump(v: &Value) -> Node {
        let n = |k: &str| v[k].as_i64().unwrap_or(-1);
        let parent = match &v["parent"] {
            Value::Number(i) => i.as_u64().map(|i| Ok(i as usize)),
            Value::String(s) => Some(Err(s.trim_start_matches("synthetic ").to_owned())),
            _ => None,
        };
        Node {
            kind: v["kind"].as_str().unwrap_or_default().to_owned(),
            name: v["name"].as_str().map(str::to_owned),
            line: n("line"),
            column: n("column"),
            last_line: n("lastLine"),
            last_column: n("lastColumn"),
            parent,
            modifiers: v["modifiers"].as_i64().unwrap_or(0),
            facts: Facts::from_dump(v),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FileNodes {
    /// URI key (`uri::key`).
    pub key: String,
    /// The source's URI as Groovy prints it.
    pub uri: String,
    pub nodes: Vec<Node>,
    /// `Unit::added` of the source when these nodes were visited.
    pub added: u64,
}

#[derive(Debug, Default)]
pub struct Visitor {
    pub files: Vec<FileNodes>,
}

impl Visitor {
    pub fn remove(&mut self, key: &str) {
        self.files.retain(|f| f.key != key);
    }

    pub fn put(&mut self, key: String, uri: String, nodes: &[Value], added: u64) {
        self.remove(&key);
        self.files.push(FileNodes {
            key,
            uri,
            nodes: nodes.iter().map(Node::from_dump).collect(),
            added,
        });
    }

    pub fn get(&self, key: &str) -> Option<&FileNodes> {
        self.files.iter().find(|f| f.key == key)
    }
}
