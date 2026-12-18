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

    // Execute the entry module; static `import fib from "fib"` resolves the
    // JavaScript module registered above and reads its `default` export.
    let main_script = format!("import fib from \"fib\";\nexport default fib({FIB_N});\n");
    let exports = modules.eval("main", &main_script)?;
    let answer: f64 = exports.get("default")?;

    println!("fib({FIB_N}) = {answer}");
    assert_eq!(answer as u64, expected_fib(FIB_N));
    Ok(())
}
