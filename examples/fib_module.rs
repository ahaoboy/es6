//! Assemble a small ES module graph and read its export from Rust.
//!
//! Run with:
//!
//! ```sh
//! cargo run --example fib_module
//! ```

use std::process::ExitCode;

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

fn main() -> ExitCode {
    // Like the CLI, run the interpreter with a generous native stack: deep
    // JavaScript recursion and debug-build VM frames need more than the
    // default Windows main-thread stack.
    match std::thread::Builder::new()
        .name("fib-module".into())
        .stack_size(64 * 1024 * 1024)
        .spawn(|| match run() {
            Ok(()) => true,
            Err(error) => {
                eprintln!("{error}");
                false
            }
        })
    {
        Ok(handle) => match handle.join() {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) | Err(_) => ExitCode::FAILURE,
        },
        Err(error) => {
            eprintln!("failed to start interpreter thread: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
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
