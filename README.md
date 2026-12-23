# es6

A small ECMAScript engine written in safe Rust, modeled on QuickJS
(quickjs-ng) and the `rquickjs` API style.

## Build and run

```sh
cargo build --release
cargo run --release -- script.js
cargo run --release -- -e 'console.log(1 + 2)'
```

The CLI is enabled by default. For library-only builds:

```sh
cargo build --release --no-default-features
```

Localized date formatting is optional because the ICU4X/CLDR data is large:

```sh
cargo build --release --features intl
```

The `intl` feature adds `Intl.DateTimeFormat` and
`Date.prototype.toLocaleString` / `toLocaleDateString` / `toLocaleTimeString`.
It uses the system time zone and DST rules; the regular Date arithmetic remains
the specification-defined UTC implementation.

Release builds use fat LTO and a single codegen unit.

CLI options:

```text
es6 [OPTIONS] [FILE] [ARGS]...

  -e, --eval <CODE>  Evaluate a source string instead of a file
  -q, --quiet        Do not print the result of a top-level expression
  -m, --module       Evaluate the input as an ES module
  -i, --interactive  Start a REPL after the script, or force REPL mode
  -c, --check        Check syntax and compilation without executing
  -h, --help         Print help
  -V, --version      Print version
```

With no `FILE` or `--eval`, piped stdin is evaluated as a script and an
interactive terminal starts the REPL. `.mjs` files and sources with top-level
`import`/`export` declarations are evaluated as modules automatically, trailing
arguments are exposed as `globalThis.scriptArgs`, and the REPL exits with
`exit()` or Ctrl+C.

## Library

The crate exposes a `Runtime` and `Context` API with lifetime-bound values,
following the style of `rquickjs`: `Context::with(|ctx| ...)` borrows a
`Ctx<'js>`, scripts are evaluated through `ctx.eval`, and `Value`, `Object`,
`Array` and `Function` carry the context lifetime. Promise reactions and
`async`/`await` continuations run through a QuickJS-style job queue that
`Context::eval` drains before returning; hosts can drive it themselves with
`Runtime::execute_pending_job`, `Runtime::is_job_pending` and
`Runtime::run_jobs`. ES modules are declared and evaluated through
`Context::declare_module` / `Context::eval_module`, which return the module's
exports namespace. JavaScript modules can be registered and composed into a
graph with `Runtime::modules` / `Context::modules`. A
`ModuleRegistry` compiles definitions once, resolves static `import`
declarations (including `export default` / `import default`), lazily evaluates
dependencies and caches their namespaces:

```rust
use es6::Result;

fn main() -> Result<()> {
    let runtime = es6::Runtime::new()?;
    let modules = runtime.modules();
    modules.define(
        "fib",
        "export default function fib(n) { return n <= 1 ? n : fib(n - 1) + fib(n - 2); }",
    )?;
    let exports = modules.eval(
        "main",
        "import fib from 'fib'; export default fib(10);",
    )?;
    let answer: f64 = exports.get("default")?;
    assert_eq!(answer, 55.0);
    Ok(())
}
```

`Runtime::define_module` and `Context::define_module` are shorthands for
registering a single module, while `Runtime::register_module` /
`ModuleRegistry::register` inject host values into the same loader.

Runnable examples:

```sh
cargo run --example fib   # JS fib module + import/export default -> 55
cargo run --example pkg   # fs/path/os: print ~/package.json name/version or null
cargo run --release --example bench  # JS fib(30) vs native Rust fib(30), 10-run average
cargo run --example repl             # minimal interactive JavaScript REPL
```

Conversions mirror rquickjs's conversion layer:

- `IntoJs<'js>` / `FromJs<'js>` convert Rust values and `Value<'js>`.
- `IntoAtom<'js>` / `FromAtom<'js>` convert object property keys;
  `Object::get`/`set`/`keys`/`props`/`values` use them.
- `IteratorJs::collect_js` and `FromIteratorJs` collect Rust iterators into
  JavaScript `Array` and `Object` values.
- `List` adapts tuples to JavaScript arrays and `Coerced<T>` performs
  JavaScript coercion.

Implementations cover primitives, strings, `Option`, tuples, arrays/slices,
vectors, lists, sets, maps (including hashbrown/indexmap), references,
`Result`, `SystemTime`, smart pointers and interior-mutability wrappers.
Custom structs implement `FromJs`/`IntoJs` directly, or derive
`serde::Deserialize` and use `Object::get_serde`; `examples/bench.rs`
demonstrates typed function registration and serde conversion of its result
object.

Rust callbacks are registered through `Function::new(ctx, callback)` or
`Func::from(callback)`. Typed arguments use `FromJs` and return values use
`IntoJs`; `This`, `Opt`, `Rest`, `Flat`, `Exhaustive`, `MutFn` and `OnceFn`
cover receiver, optional/rest arguments and stateful closures. JavaScript
functions retrieved from the VM can be called with Rust values through
`call((arg1, arg2))`:

Rust futures and JavaScript promises interoperate through `Async`, `Promised`,
`Promise` and `MaybePromise`. `Async` registers a future-returning Rust
function as a JavaScript async function returning a Promise; `Promised` wraps
a Future as a value that JavaScript can `await`; and `Promise::finish` or
`Promise::into_future` retrieves results from JavaScript async functions:

```rust
let add_one = es6::Function::new(ctx, es6::Async(|x: i32| async move { x + 1 }))?;
ctx.globals().set("addOne", add_one)?;
let promise: es6::Promise = ctx.eval("(async () => await addOne(41))()")?;
assert_eq!(promise.finish::<i32>()?, 42);

let js_async: es6::Function = ctx.eval("(async x => x * 2)")?;
let promise: es6::Promise = js_async.call((21,))?;
assert_eq!(promise.finish::<i32>()?, 42);
```

```rust
let add = Function::new(ctx, |a: i32, b: i32| a + b)?;
ctx.globals().set("add", add)?;

let js_add: Function = ctx.eval("(a, b) => a + b")?;
let result: i32 = js_add.call((2, 3))?;
```

The engine also exposes rquickjs-style handles for `BigInt`, `Symbol`/`Atom`,
`Proxy`, `ArrayBuffer` and `TypedArray`:

- BigInt literals (`123n`), arithmetic, bitwise and comparison operators,
  `BigInt.asIntN`/`asUintN` and arbitrary-precision values; Rust uses
  `BigInt::from_i64`/`from_u64` and `to_i64`.
- Full symbol primitives, `Symbol.for`/`keyFor`, well-known symbols and
  symbol-keyed properties; `Symbol::new`, `with_description`, `new_global`
  and `description` mirror rquickjs.
- `new Proxy(target, handler)` with `Proxy.revocable`, all ECMAScript traps
  (including callable/constructable proxies), and the `ProxyHandler` builder
  for Rust get/set/has/delete/apply/construct traps. `Reflect` is provided
  as well.
- `ArrayBuffer` (including `slice`, `transfer`, detach and external/immutable
  backing sources), `DataView`, nine numeric typed arrays plus
  `BigInt64Array`/`BigUint64Array`, and `TypedArray<T>`/`U8Clamped` Rust
  wrappers with `as_slice`, `as_bytes` and `ArrayBuffer` conversion.

Schema-based serde conversion is enabled by default through the `serde`
feature, exposing `Object::get_serde`, `Value::as_serde` and
`es6::from_js_value`. Build with `--no-default-features` to omit the serde
feature.

When embedding from a regular binary, `es6::run(f)` executes a closure on the
recommended large native stack and removes the need to manually configure a
`thread::Builder` in every entry point.

## Garbage collection

Objects, environments and native data cells use a QuickJS-style reference
counting collector with cycle removal (`JSGCObjectHeader`, `gc_decref`,
`gc_scan`, `gc_free_cycles`, `JS_RunGC`) in `src/gc.rs`. Every allocation
starts with an intrusive header holding its reference count and heap-list
links; `Gc<T>` handles own a reference, so acyclic garbage is freed
immediately on the last drop without tracing. Only reference cycles need the
collector, which subtracts internal references, rescans survivors and frees
the unreachable remainder. Environment slots live inline in the allocation
instead of a separate buffer, and `WeakMap`/`WeakSet` entries use per-key
weak reference lists (`JSWeakRefRecord`) for ephemeron semantics.
Collections run when the heap crosses an adaptive byte threshold (1.5x the
live size after each collection), and `Runtime::run_gc` forces a cycle
collection. A collection that would observe a mutably borrowed cell is
deferred to the next call or job boundary.

## Module layout

```text
src/
  lexer/      token types + byte-oriented scanner (quickjs next_token)
  parser/     statement, expression, function and class parsing
  ast.rs      syntax tree
  compiler/   scope resolution + bytecode emission, split like the
              QuickJS passes (statements / expressions / classes / patterns)
  bytecode.rs opcode set, mirroring quickjs-opcode.h
  vm/         activation records, dispatch loop, call machinery, property
              paths with inline caches, iteration protocol, generators
  object/     object model, exotic payloads, public handles
  gc.rs       QuickJS-style reference counting + cycle collector
  promise.rs  promise reactions, combinator records, job queue
  runtime.rs  Realm, Runtime and Context
  builtins/   one module per constructor/prototype pair
              (`intl.rs` is compiled with the optional `intl` feature)
  coerce.rs   ToPrimitive/ToNumber/ToString and UTF-16 helpers
  api.rs      rquickjs-shaped lifetime-bound handles
  module.rs   module declaration, evaluation and exports
  string.rs   thin reference-counted JS strings
```

## Performance

The VM keeps locals on the frame stack for non-capturing functions, uses a
frame pool, and fuses the common hot paths: loop increments and tests,
comparisons with branches, integer arithmetic and assignments, and global
and property reads with inline caches. Strings are thin reference-counted
values so every JS value stays at 16 bytes, and the release profile enables
fat LTO with a single codegen unit.

Additional hot-path work:

- One fused dispatch switch (the QuickJS `JS_CallInternal` shape) with the
  program counter and bytecode slice held in locals; splitting the dispatch
  into a "hot" pre-pass and a second full match measurably hurt and was
  removed.
- Superinstructions for the dominant patterns: fused comparison/branch and
  loop heads (`ForNext*`), fused `local.prop` reads and writes, fused
  `local += object.prop`, fused `local.method(args)` / `this.method(args)`
  calls, fused parameter binding, and declared-function calls skip the
  per-call self-name binding.
- Integral literals use a direct `PushInt` opcode, environment depth-zero
  reads avoid the parent walk, and call frames clone the callee only when the
  body actually reads `callee`/`super`, keeping the hot opcode payload within
  the 16-byte dispatch budget.
- `for (let ...)` and `for (const ... of ...)` bindings are only materialized
  per iteration when a nested function can observe them, so the common loop
  compiles to the same fused shape as a `var` loop.
- Capture is tracked per binding, like QuickJS' `JSVarDef.is_captured`: a
  function that contains a closure keeps uncaptured locals in flat frame
  slots and stores only captured bindings in its environment. Bytecode slot
  operands carry an environment bit, so the existing fused instructions work
  for both storage classes without extra dispatch.
- Objects use a shared, interned shape (`Rc<Shape>` with a slot-aligned
  `Vec<Property>`), the counterpart of QuickJS' `JSShape` and its transition
  table. Creating a literal or a constructor-built object copies a shape
  pointer and a property vector instead of rebuilding a hash map, and
  property inline caches validate the shape id before reading the cached
  slot directly.
- Property inline caches carry the per-site canonical key and a prepared
  object-literal layout, so repeated literal evaluation does not re-hash or
  re-parse keys; `.prototype` is created lazily and function names reuse a
  per-bytecode atom. Each site keeps up to four recent shapes (own slots, or
  receiver shapes sharing the cached prototype holder), matching the
  polymorphism of real object graphs instead of thrashing a single entry.
  Constructor field writes reuse the interned shape transition and slot
  cached on first insertion.
- Strings are ASCII-fast: `length`, `charAt`, `charCodeAt`, `substring`,
  `slice`, `substr` and `String.fromCharCode` avoid the UTF-16
  encode/decode round trip for the overwhelmingly common ASCII case.
- The call path avoids redundant reference traffic: the common bytecode
  call does not clone the `JsFunction` handle, the callee's `this` is
  resolved lazily (sloppy calls that never read it skip the global object),
  the argument vector is inline for up to four arguments, and a call in
  statement position drops its result inside the call (`CallDiscard`)
  instead of pushing and popping it. `run_loop` recycles its frame directly
  on every non-suspending exit.
- `Map`/`Set` are insertion-ordered hash tables with SameValueZero keys
  (linear scanning was quadratic before), and primitive string receivers no
  longer allocate a temporary wrapper object per property access.

Measured with the micro-kernels in this repository against qjs-ng on the
same machine (pinned to one core): integer loops are ~1.3x QuickJS, own
property access ~1.65x, prototype property access ~1.75x, object allocation
~2x, a one-argument call ~2x, and `Map`/`Set` and exception handling are
faster than QuickJS; regexp execution is at parity. The V8 benchmark suite
runs at roughly 0.4 of qjs-ng's score. The remaining gap is dominated by
the opcode dispatch loop and the reference-counted `Rc<RefCell>` value
model rather than by frame allocation or property layout: complex
expressions cost 2.5-3.8x while a plain increment loop is only 1.3x, and
recursive call micro-benchmarks are ~6x because every opcode pays a `match`
dispatch and `Result` return.

Deep recursion is bounded by `Context::set_max_call_depth` (a `RangeError`
like QuickJS' stack limit); the CLI runs the engine on a 64 MB stack.

## Limitations

- No JIT; no `Proxy`/`Reflect`, BigInt, or dynamic `import()`.
- Async generators are not supported; `WeakMap`/`WeakSet` keys must be
  objects.
- Strings are UTF-8 backed; unpaired surrogates become U+FFFD, and the
  engine cannot represent lone surrogate code units (UTF-16 code-unit
  indexing and lengths are correct).
- Date local-time getters/setters and `getTimezoneOffset()` remain UTC. With
  the optional `intl` feature, `Date.prototype.toLocale*` and
  `Intl.DateTimeFormat` use the system time zone and DST rules; other Intl
  constructors and the full ECMA-402 option set are not implemented.
