//! Unit 6 onwards: the Java server's workspace state mirrored in Rust, from the client's
//! messages alone (open documents, the session's compilation unit and its source order, the AST
//! node index per file with the staleness the Java server has), and the providers ported so far
//! (document and workspace symbols, definition and type definition). The front door feeds it every client message.

pub mod javamap;
pub mod nav;
pub mod services;
pub mod symbols;
pub mod tracker;
pub mod unit;
pub mod uri;
pub mod visitor;

pub use services::{Reply, Services};
