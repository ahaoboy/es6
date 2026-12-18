//! Assemble a small ES module graph and read its export from Rust.
//!
//! Run with:
//!
//! ```sh
//! cargo run --example fib
//! ```

use es6::Result;

/// Fibonacci argument for the example; change it to test other inputs.
const FIB_N: u64 = 30;

const FIB_MODULE: &str = r#"
export default function fib(n) {
    return n <= 1 ? n : fib(n - 1) + fib(n - 2);
}
"#;

const MAIN_SCRIPT: &str = r#"
import fib from "fib";
export default fib(globalThis.FIB_N);
"#;

fn main() {
    if let Err(error) = es6::run(fib) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn expected_fib(n: u64) -> u64 {
    let (mut a, mut b) = (0u64, 1u64);
    for _ in 0..n {
        (a, b) = (b, a + b);
    }
    a
}

fn fib() -> Result<()> {
    let runtime = es6::Runtime::new()?;

    // A ModuleRegistry compiles module definitions once and evaluates them
    // lazily when imported or requested.
    let modules = runtime.modules();
    modules.define("fib", FIB_MODULE)?;

    // Inject the test parameter through globalThis; no source rewriting.
    runtime
        .context()
        .global()
        .set("FIB_N", es6::JsValue::number(FIB_N as f64));

    // Execute the entry module; static `import fib from "fib"` resolves the
    // JavaScript module registered above and reads its `default` export.
    let exports = modules.eval("main", MAIN_SCRIPT)?;
    let answer: f64 = exports.get("default")?;

    println!("fib({FIB_N}) = {answer}");
    assert_eq!(answer as u64, expected_fib(FIB_N));
    Ok(())
}
