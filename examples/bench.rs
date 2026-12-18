//! Benchmark the JavaScript `fib` module against a native Rust `fib`
//! function exposed to JavaScript as a host module.
//!
//! Run with:
//!
//! ```sh
//! cargo run --release --example bench
//! ```

use es6::{IntoJs, JsValue, Result};

const JS_FIB: &str = r#"
export default function fib(n) {
    return n <= 1 ? n : fib(n - 1) + fib(n - 2);
}
"#;

const BENCH_SCRIPT: &str = r#"
import jsFib from "fib_js";
import rsFib from "fib_rs";

const n = 15;
const targetMs = 250;

function measure(fn) {
    fn(n); // warm up
    let calls = 0;
    let total = 0;
    const start = Date.now();
    let elapsed = 0;
    do {
        total += fn(n);
        calls++;
        elapsed = Date.now() - start;
    } while (elapsed < targetMs);
    return {
        calls,
        ms: elapsed,
        ns: elapsed * 1e6 / calls,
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
    jsCalls: js.calls,
    jsMs: js.ms,
    jsNs: js.ns,
    rustCalls: rust.calls,
    rustMs: rust.ms,
    rustNs: rust.ns,
    speedup: js.ns / rust.ns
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
        let exports = ctx.eval_module("bench", BENCH_SCRIPT)?;
        let default: JsValue = exports.get("default")?;
        let result = default
            .as_object()
            .ok_or_else(|| es6::Error::message("benchmark result is not an object"))?;
        let n = result.get("n").as_number().unwrap_or(0.0);
        let js_calls = result.get("jsCalls").as_number().unwrap_or(0.0);
        let js_ms = result.get("jsMs").as_number().unwrap_or(0.0);
        let js_ns = result.get("jsNs").as_number().unwrap_or(0.0);
        let rust_calls = result.get("rustCalls").as_number().unwrap_or(0.0);
        let rust_ms = result.get("rustMs").as_number().unwrap_or(0.0);
        let rust_ns = result.get("rustNs").as_number().unwrap_or(0.0);
        let speedup = result.get("speedup").as_number().unwrap_or(0.0);

        println!("fib({}) benchmark", n as u64);
        println!(
            "  JS  : {:>5} calls in {:>4} ms = {:>10.0} ns/call",
            js_calls as u64, js_ms as u64, js_ns
        );
        println!(
            "  Rust: {:>5} calls in {:>4} ms = {:>10.0} ns/call",
            rust_calls as u64, rust_ms as u64, rust_ns
        );
        println!("  Rust is {speedup:.1}x faster");
        Ok(())
    })
}
