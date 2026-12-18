//! Benchmark the JavaScript `fib` module against a native Rust `fib`
//! function exposed to JavaScript as a host module.
//!
//! Run with:
//!
//! ```sh
//! cargo run --release --example bench
//! ```

use es6::{IntoJs, JsValue, Result};

/// Input and repeat count for the benchmark; change these to test other runs.
const FIB_N: u64 = 30;
const ROUNDS: u64 = 10;

const JS_FIB: &str = r#"
export default function fib(n) {
    return n <= 1 ? n : fib(n - 1) + fib(n - 2);
}
"#;

const BENCH_SCRIPT: &str = r#"
import jsFib from "fib_js";
import rsFib from "fib_rs";

const n = globalThis.FIB_N;
const rounds = globalThis.ROUNDS;

function measure(fn) {
    let total = 0;
    const start = Date.now();
    for (let i = 0; i < rounds; i++) {
        total += fn(n);
    }
    const elapsed = Date.now() - start;
    return {
        rounds,
        totalMs: elapsed,
        avgMs: elapsed / rounds,
        total
    };
}

const expected = jsFib(n);
if (rsFib(n) !== expected) {
    throw new Error("fib result mismatch");
}
const js = measure(jsFib);
const rust = measure(rsFib);
export default {
    n,
    rounds,
    jsTotalMs: js.totalMs,
    jsAvgMs: js.avgMs,
    rustTotalMs: rust.totalMs,
    rustAvgMs: rust.avgMs,
    speedup: js.avgMs / rust.avgMs,
    result: expected
};
"#;

fn fib_rust(n: u64) -> u64 {
    if n <= 1 {
        n
    } else {
        fib_rust(n - 1) + fib_rust(n - 2)
    }
}

fn main() {
    if let Err(error) = es6::run(bench) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn bench() -> Result<()> {
    let runtime = es6::Runtime::new()?;
    let modules = runtime.modules();
    let ctx = runtime.context();

    // JavaScript implementation loaded through the JS module loader.
    modules.define("fib_js", JS_FIB)?;

    // Native Rust implementation exposed as a host module with a default
    // export, so the benchmark calls both implementations through JS.
    let rust_fib = ctx.function("fib", 1, |_realm, _this, arguments| {
        let n = arguments
            .first()
            .and_then(|value| value.as_number())
            .unwrap_or(0.0);
        let n = if n <= 0.0 { 0 } else { n as u64 };
        Ok(JsValue::number(fib_rust(n) as f64))
    });
    let host = ctx.object();
    host.set("default", rust_fib.into_js());
    modules.register("fib_rs", JsValue::Object(host.into_ref()));

    ctx.with(|ctx| -> Result<()> {
        // Inject benchmark parameters via globalThis instead of modifying the
        // module source string.
        let globals = ctx.globals();
        globals.set("FIB_N", FIB_N as f64)?;
        globals.set("ROUNDS", ROUNDS as f64)?;
        let exports = ctx.eval_module("bench", BENCH_SCRIPT)?;
        let default: JsValue = exports.get("default")?;
        let result = default
            .as_object()
            .ok_or_else(|| es6::Error::message("benchmark result is not an object"))?;
        let n = result.get("n").as_number().unwrap_or(0.0);
        let rounds = result.get("rounds").as_number().unwrap_or(0.0);
        let js_total_ms = result.get("jsTotalMs").as_number().unwrap_or(0.0);
        let js_avg_ms = result.get("jsAvgMs").as_number().unwrap_or(0.0);
        let rust_total_ms = result.get("rustTotalMs").as_number().unwrap_or(0.0);
        let rust_avg_ms = result.get("rustAvgMs").as_number().unwrap_or(0.0);
        let speedup = result.get("speedup").as_number().unwrap_or(0.0);

        println!("fib({}) benchmark ({} rounds)", n as u64, rounds as u64);
        println!(
            "  JS  : avg {:>9.3} ms/call (total {:>4} ms / {} calls)",
            js_avg_ms, js_total_ms as u64, rounds as u64
        );
        println!(
            "  Rust: avg {:>9.3} ms/call (total {:>4} ms / {} calls)",
            rust_avg_ms, rust_total_ms as u64, rounds as u64
        );
        println!("  Rust is {speedup:.1}x faster");
        Ok(())
    })
}
