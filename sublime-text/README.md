# Groovy Language Server with Sublime Text

Learn how to configure [Sublime Text](https://www.sublimetext.com/) to add code intelligence for Groovy using the [Groovy Language Server](https://github.com/prominic/groovy-language-server).

1. Install the [LSP package](https://github.com/tomv564/LSP) for Sublime Text.

2. Download the [Groovy Language Server](https://github.com/prominic/groovy-language-server) source code from Github, and build the server with `cargo build --release -p groovy-language-server` in _rust_ (it needs [Rust](https://rustup.rs)). The server reads JDK classes from a JDK: set `JAVA_HOME`, or have `java` on your `PATH`.

3. In Sublime Text, go to the **Preferences** menu → **Package Settings** → **LSP** → **Settings**. This will open the LSP package settings.

4. In _LSP.sublime-settings — User_, add the configuration for the Groovy Language Server:

   ```json
   {
     "clients": {
       "groovy-language-server": {
         "enabled": true,
         "command": [
           "/absolute/path/to/groovy-language-server/rust/target/release/groovy-language-server"
         ],
         "languageId": "groovy",
         "syntaxes": ["Packages/Groovy/Groovy.sublime-syntax"],
         "scopes": ["source.groovy"]
       }
     }
   }
   ```

   Be sure to change _/absolute/path/to/..._ to the real location of the built server on your computer. It **must** be an absolute path.
