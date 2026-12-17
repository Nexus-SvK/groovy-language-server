//! Times `parser::parse` per file: `cargo run --release --example parse_time -- <files>`.
use std::time::Instant;

fn main() -> Result<(), String> {
    let g = groovyls_grammar::grammar()?;
    let info = groovyls_grammar::parser::info()?;
    let mut times = Vec::new();
    for f in std::env::args().skip(1) {
        let text = std::fs::read_to_string(&f).map_err(|e| e.to_string())?;
        let t = Instant::now();
        let p = groovyls_grammar::parser::parse(g, info, &text);
        times.push((
            t.elapsed().as_secs_f64() * 1000.0,
            p.parser.tokens.size(),
            f,
        ));
    }
    times.sort_by(|a, b| b.0.total_cmp(&a.0));
    let total: f64 = times.iter().map(|t| t.0).sum();
    println!("{} files, {total:.0} ms", times.len());
    for (ms, tokens, f) in times.iter().take(8) {
        println!("{ms:8.1} ms {tokens:6} tokens {f}");
    }
    Ok(())
}
