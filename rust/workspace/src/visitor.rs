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
    /// The node's facts as the resolver dumps them (types, accessed variable, ...).
    pub facts: Value,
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
            facts: v.clone(),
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
