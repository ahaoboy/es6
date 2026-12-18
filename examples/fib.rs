//! Assemble a small ES module graph and read its export from Rust.
//!
//! Run with:
//!
//! ```sh
//! cargo run --example fib
//! ```

use es6::Result;

const FIB_MODULE: &str = r#"
export default function fib(n) {
    return n <= 1 ? n : fib(n - 1) + fib(n - 2);
}
"#;

const MAIN_SCRIPT: &str = r#"
import fib from "fib";
export default fib(10);
"#;

fn main() {
    if let Err(error) = es6::run(fib) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn fib() -> Result<()> {
    let runtime = es6::Runtime::new()?;

    // A ModuleRegistry compiles module definitions once and evaluates them
    // lazily when imported or requested.
    let modules = runtime.modules();
    modules.define("fib", FIB_MODULE)?;

    // Execute the entry module; static `import fib from "fib"` resolves the
    // JavaScript module registered above and reads its `default` export.
    let exports = modules.eval("main", MAIN_SCRIPT)?;
    let answer: f64 = exports.get("default")?;

    println!("fib(10) = {answer}");
    assert_eq!(answer, 55.0);
    Ok(())
}
