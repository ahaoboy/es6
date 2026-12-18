//! Benchmark the JavaScript `fib` module against a native Rust `fib`
//! function exposed to JavaScript as a host module.
//!
//! Run with:
//!
//! ```sh
//! cargo run --release --example bench
//! ```

use es6::{Ctx, FromJs, JsValue, Object, Result, Value};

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

/// Typed Rust view of the object returned by the benchmark module.
#[derive(Debug)]
struct BenchResult {
    n: u64,
    rounds: u64,
    js_total_ms: f64,
    js_avg_ms: f64,
    rust_total_ms: f64,
    rust_avg_ms: f64,
    speedup: f64,
}

impl<'js> FromJs<'js> for BenchResult {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let object = Object::from_js(ctx, value)?;
        Ok(Self {
            n: object.get("n")?,
            rounds: object.get("rounds")?,
            js_total_ms: object.get("jsTotalMs")?,
            js_avg_ms: object.get("jsAvgMs")?,
            rust_total_ms: object.get("rustTotalMs")?,
            rust_avg_ms: object.get("rustAvgMs")?,
            speedup: object.get("speedup")?,
        })
    }
}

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

    ctx.with(|ctx| -> Result<()> {
        // Expose the native Rust implementation as a host module with a
        // default export; `IntoJs` converts the function in this context.
        let host = ctx.object();
        host.set("default", rust_fib)?;
        modules.register("fib_rs", host.into_value().into_raw());

        // Inject benchmark parameters via globalThis instead of modifying the
        // module source string.
        let globals = ctx.globals();
        globals.set("FIB_N", FIB_N as f64)?;
        globals.set("ROUNDS", ROUNDS as f64)?;
        let exports = ctx.eval_module("bench", BENCH_SCRIPT)?;
        let result: BenchResult = exports.get("default")?;

        println!("fib({}) benchmark ({} rounds)", result.n, result.rounds);
        println!(
            "  JS  : avg {:>9.3} ms/call (total {:>4} ms / {} calls)",
            result.js_avg_ms, result.js_total_ms as u64, result.rounds
        );
        println!(
            "  Rust: avg {:>9.3} ms/call (total {:>4} ms / {} calls)",
            result.rust_avg_ms, result.rust_total_ms as u64, result.rounds
        );
        println!("  Rust is {:.1}x faster", result.speedup);
        Ok(())
    })
}
