//! The Groovy language server, in Rust (ported from the Java server, ADR-001).
//!
//! An LSP server on stdio. It reads JDK classes from the JDK it finds: `JAVA_HOME`, else `java` on
//! `PATH` (rust/classpath, unit 3).

mod frame;
mod server;

use std::process::ExitCode;

fn main() -> ExitCode {
    let jdk = groovyls_classpath::jdk::find_jdk(None).map(|(j, _)| j);
    match server::run(jdk) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("groovy-language-server: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::server;
    use groovyls_workspace::Reply;
    use serde_json::json;

    #[test]
    fn requests_the_server_does_not_implement_get_java_s_errors() {
        assert_eq!(
            server::answer("textDocument/hover", &json!(1), Reply::Failed)["error"]["code"],
            -32603
        );
        let answer = |m: &str| server::answer(m, &json!(1), Reply::NotMine);
        assert_eq!(answer("textDocument/formatting")["error"]["code"], -32603);
        assert_eq!(answer("custom/notAMethod")["error"]["code"], -32601);
        assert_eq!(
            answer("$/unknownRequest")["result"],
            serde_json::Value::Null
        );
        assert_eq!(answer("shutdown")["result"], json!({}));
        assert!(answer("initialize")["result"]["capabilities"]["hoverProvider"] == true);
    }
}
