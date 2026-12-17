# Groovy Language Server

A [language server](https://microsoft.github.io/language-server-protocol/) for [Groovy](http://groovy-lang.org/). It is designed specifically for [Moonshine IDE](https://moonshine-ide.com), but it may work in other editors and environments.

The following language server protocol requests are currently supported:

- completion
- definition
- documentSymbol
- hover
- references
- rename
- signatureHelp
- symbol
- typeDefinition

The following configuration options are supported:

- groovy.java.home (`string` - sets a custom JDK path)
- groovy.classpath (`string[]` - sets a custom classpath to include _.jar_ files)

## Build

The server is written in Rust (_rust/app_). To build it, run:

```sh
cargo build --release --manifest-path rust/Cargo.toml -p groovy-language-server
```

This will create _rust/target/release/groovy-language-server_.

The original Java server is kept as the reference the Rust server was ported from and checked
against (_rust/MAP.md_); `./gradlew build` still builds it as _build/libs/groovy-language-server-all.jar_.

## Run

To run the language server, use the following command:

```sh
rust/target/release/groovy-language-server
```

Language server protocol messages are passed using standard I/O. The server reads JDK classes from
a JDK: it uses `JAVA_HOME`, or `java` on the `PATH`.

## Editors and IDEs

A sample language extension for Visual Studio Code is available in the _vscode-extension_ directory. There are no plans to release this extension to the VSCode Marketplace.

Instructions for setting up the language server in Sublime Text is available in the _sublime-text_ directory. Configuring the language server in other editors will likely be very similar.

Moonshine IDE natively provides a Grails project type that automatically configures the language server.
