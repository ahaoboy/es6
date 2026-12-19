//! Optional host modules exposed through a Node-style `require()`.
//!
//! Each submodule can be enabled independently through Cargo features. The
//! `modules` feature (enabled by default) turns on the full set.

#[cfg(feature = "abort")]
pub(crate) mod abort;
#[cfg(feature = "assert")]
pub(crate) mod assert;
#[cfg(feature = "buffer")]
pub(crate) mod buffer;
#[cfg(feature = "child_process")]
pub(crate) mod child_process;
#[cfg(feature = "console")]
pub(crate) mod console;
#[cfg(feature = "events")]
pub(crate) mod events;
#[cfg(feature = "fs")]
pub(crate) mod fs;
#[cfg(feature = "os")]
pub(crate) mod os;
#[cfg(feature = "path")]
pub(crate) mod path;
#[cfg(feature = "perf_hooks")]
pub(crate) mod perf_hooks;
#[cfg(feature = "shared")]
pub(crate) mod shared;
#[cfg(feature = "timers")]
pub(crate) mod timers;
#[cfg(feature = "url")]
pub(crate) mod url;
#[cfg(feature = "util")]
pub(crate) mod util;

#[cfg(any(feature = "fs", feature = "os", feature = "path"))]
use crate::object::ObjRef;
use crate::object::Property;
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

pub(crate) fn install(realm: &mut Realm) {
    #[cfg(feature = "timers")]
    timers::install_globals(realm);
    #[cfg(feature = "perf_hooks")]
    perf_hooks::install(realm);
    #[cfg(feature = "url")]
    url::install(realm);
    #[cfg(feature = "util")]
    util::install(realm);
    #[cfg(feature = "abort")]
    abort::install(realm);
    #[cfg(feature = "buffer")]
    buffer::install(realm);
    #[cfg(feature = "console")]
    console::install(realm);

    let require = realm.native_function("require", 1, require_module);
    crate::builtins::define_builtin_object(
        realm,
        "require",
        &require.as_object().expect("native function").to_ref(),
    );
}

fn require_module(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let name = match crate::builtins::arg(arguments, 0) {
        JsValue::String(name) => name.to_string(),
        value => crate::vm::to_string(realm, value)?,
    };
    let name = name.strip_prefix("node:").unwrap_or(&name);

    let cache_key = match name {
        "fs/promises" => "fs/promises",
        "path/posix" | "path/win32" => "path",
        "assert/strict" => "assert",
        other => other,
    };
    if let Some(module) = realm.module_store.get_cached(name) {
        return Ok(module);
    }
    if let Some(module) = crate::module::load_module(realm, name)? {
        return Ok(module);
    }
    if cache_key != name {
        if let Some(module) = realm.module_store.get_cached(cache_key) {
            return Ok(module);
        }
        if let Some(module) = crate::module::load_module(realm, cache_key)? {
            return Ok(module);
        }
    }

    let module: Option<JsValue> = match name {
        #[cfg(feature = "abort")]
        "abort" => Some(abort::module(realm)),
        #[cfg(feature = "assert")]
        "assert" | "assert/strict" => Some(assert::module(realm)),
        #[cfg(feature = "buffer")]
        "buffer" => Some(buffer::module(realm)),
        #[cfg(feature = "child_process")]
        "child_process" => Some(child_process::module(realm)),
        #[cfg(feature = "console")]
        "console" => Some(console::module(realm)),
        #[cfg(feature = "events")]
        "events" => Some(events::module(realm)),
        #[cfg(feature = "fs")]
        "fs" => Some(fs::module(realm)),
        #[cfg(feature = "fs")]
        "fs/promises" => Some(fs::promises_module(realm)),
        #[cfg(feature = "os")]
        "os" => Some(os::module(realm)),
        #[cfg(feature = "path")]
        "path" => Some(path::module(realm)),
        #[cfg(feature = "path")]
        "path/posix" | "path/win32" => Some(path::module(realm)),
        #[cfg(feature = "perf_hooks")]
        "perf_hooks" => Some(perf_hooks::module(realm)),
        #[cfg(feature = "timers")]
        "timers" => Some(timers::module(realm)),
        #[cfg(feature = "url")]
        "url" => Some(url::module(realm)),
        #[cfg(feature = "util")]
        "util" => Some(util::module(realm)),
        _ => None,
    };

    match module {
        Some(module) => {
            realm
                .module_store
                .cache(cache_key, module.clone());
            Ok(module)
        }
        None => {
            let error = realm.error_object("Error", &format!("Cannot find module '{name}'"));
            if let JsValue::Object(object) = &error {
                object
                    .borrow_mut()
                    .define("code", Property::data(JsValue::string("MODULE_NOT_FOUND")));
            }
            Err(error)
        }
    }
}

#[cfg(any(feature = "fs", feature = "os", feature = "path"))]
pub(crate) fn set(object: &ObjRef, name: &str, value: impl Into<JsValue>) {
    object
        .borrow_mut()
        .define(name, Property::data(value.into()));
}

#[cfg(any(feature = "fs", feature = "os", feature = "path"))]
pub(crate) fn set_method(
    realm: &mut Realm,
    object: &ObjRef,
    name: &str,
    length: u32,
    function: impl Fn(&mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'static,
) {
    let function = realm.native_function(name, length, function);
    object.borrow_mut().define(name, Property::hidden(function));
}

#[cfg(any(feature = "fs", feature = "os", feature = "path", feature = "timers"))]
pub(crate) fn argument(arguments: &[JsValue], index: usize) -> JsValue {
    arguments.get(index).cloned().unwrap_or(JsValue::Undefined)
}

#[cfg(any(feature = "fs", feature = "path"))]
pub(crate) fn string_argument(
    realm: &mut Realm,
    arguments: &[JsValue],
    index: usize,
) -> JsResult<String> {
    crate::vm::to_string(realm, argument(arguments, index))
}

#[cfg(any(feature = "fs", feature = "os", feature = "timers"))]
pub(crate) fn number_argument(
    realm: &mut Realm,
    arguments: &[JsValue],
    index: usize,
    default: f64,
) -> JsResult<f64> {
    let value = argument(arguments, index);
    if value.is_undefined() {
        return Ok(default);
    }
    crate::vm::to_number(realm, value)
}

#[cfg(feature = "fs")]
pub(crate) fn promise_value(realm: &mut Realm, result: JsResult<JsValue>) -> JsResult<JsValue> {
    let promise = realm.promise();
    match result {
        Ok(value) => crate::promise::resolve(realm, &promise, value)?,
        Err(error) => crate::promise::reject(realm, &promise, error)?,
    }
    Ok(JsValue::Object(promise))
}

#[cfg(all(test, feature = "modules"))]
mod tests {
    use crate::runtime::Runtime;
    use crate::value::JsValue;

    fn run_source(source: &str) {
        let runtime = Runtime::new().expect("runtime");
        if let Err(error) = runtime.eval(source) {
            panic!("module test failed: {error}\n{source}");
        }
    }

    fn eval_bool(runtime: &Runtime, source: &str) -> bool {
        match runtime.eval(source) {
            Ok(JsValue::Bool(value)) => value,
            Ok(other) => panic!("expected bool, got {other:?}"),
            Err(error) => panic!("eval failed: {error}"),
        }
    }

    #[test]
    fn path_module_semantics() {
        run_source(
            r#"
            const path = require("node:path");
            const sep = path.sep;
            function eq(a, b, m) { if (a !== b) throw new Error(m + ": " + a + " !== " + b); }
            eq(path.basename("/foo/bar/baz.txt"), "baz.txt", "basename");
            eq(path.basename("/foo/bar/baz.txt", ".txt"), "baz", "basename suffix");
            eq(path.basename("/tmp/.txt", ".txt"), ".txt", "basename dot suffix");
            eq(path.basename("aaa", "aaa"), "", "basename equal");
            eq(path.dirname("/foo/bar/baz.txt"), "/foo/bar", "dirname");
            eq(path.extname(".eslintrc.json"), ".json", "extname");
            eq(path.parse("/home/user/.eslintrc.json").name, ".eslintrc", "parse name");
            eq(path.join("foo", ".."), ".", "join empty");
            eq(path.join("..", "foo"), ".." + sep + "foo", "join leading");
            eq(path.join("foo", "/bar"), "foo" + sep + "bar", "join middle");
            eq(path.normalize("../foo/../../bar"), ".." + sep + ".." + sep + "bar", "normalize");
            eq(path.relative("dir1/subdir1", "dir2/subdir2"), ".." + sep + ".." + sep + "dir2" + sep + "subdir2", "relative");
            if (!path.isAbsolute("/foo")) throw new Error("isAbsolute");
            if (path.isAbsolute("foo")) throw new Error("isAbsolute false");
            "#
        );
    }

    #[test]
    fn url_module_semantics() {
        run_source(
            r#"
            const urlmod = require("node:url");
            const URL = urlmod.URL;
            const URLSearchParams = urlmod.URLSearchParams;
            function eq(a, b, m) { if (a !== b) throw new Error(m + ": " + JSON.stringify(a) + " !== " + JSON.stringify(b)); }
            let u = new URL("https://www.example.com");
            eq(u.toString(), "https://www.example.com/", "toString");
            eq(new URL("/base", "https://www.example.com").toString(), "https://www.example.com/base", "base");
            if (!URL.canParse("https://example.com") || URL.canParse("not_valid")) throw new Error("canParse");
            if (URL.parse("not_valid") !== null) throw new Error("parse invalid");
            u.port = "1234";
            eq(u.toString(), "https://www.example.com:1234/", "port");
            u = new URL("https://www.example.com/?foo=bar&baz=qux");
            u.searchParams.set("foo", "new-value");
            eq(u.toString(), "https://www.example.com/?foo=new-value&baz=qux", "searchParams sync");
            const sp = new URLSearchParams("topic=api&a=1&a=2");
            eq(sp.size, 3, "params size");
            eq(sp.getAll("a").join(","), "1,2", "params getAll");
            const iter = new URLSearchParams([["foo", "1"], ["bar", "2"]][Symbol.iterator]());
            eq(iter.get("foo"), "1", "params iterator");
            let keys = "";
            for (const key of new URLSearchParams("a=1&b=2").keys()) keys += key;
            eq(keys, "ab", "params keys iterator");
            eq(urlmod.domainToUnicode("xn--d1mi3b5c.com"), "㶠㶤㷀㶱.com", "domainToUnicode");
            eq(urlmod.domainToASCII("مثال.com"), "xn--mgbh0fb.com", "domainToASCII");
            eq(urlmod.fileURLToPath(new URL("file:///path/to/file.txt")), "/path/to/file.txt", "fileURLToPath");
            const formatted = urlmod.format(new URL("https://a:b@測試?abc#foo"), { fragment: false, unicode: true, auth: false });
            eq(formatted, "https://測試/?abc", "format");
            "#
        );
    }

    #[test]
    fn util_assert_abort_and_console() {
        run_source(
            r#"
            const util = require("node:util");
            const assert = require("assert");
            function eq(a, b, m) { if (a !== b) throw new Error(m + ": " + JSON.stringify(a) + " !== " + JSON.stringify(b)); }
            eq(util.format("%s:%d", "a", 4), "a:4", "format");
            eq(util.format("Hello %%, %s!", "Bob"), "Hello %, Bob!", "format percent");
            eq(util.format("Unmatched: %s %x %% %q", "one", "two"), "Unmatched: one %x % %q two", "format unknown");
            eq(util.format([Symbol(), Symbol("a")]), "[ Symbol(), Symbol(a) ]", "format symbols");
            eq(util.inspect({ a: 1, b: [1, 2] }), "{\n  a: 1,\n  b: [ 1, 2 ]\n}", "inspect");
            eq(util.styleText(["bold", "red"], "hi"), "\x1b[1m\x1b[31mhi\x1b[39m\x1b[22m", "styleText");
            const custom = { [util.inspect.custom]: { customKey: "custom-value" } };
            eq(util.inspect(custom), "{\n  customKey: 'custom-value'\n}", "inspect custom");
            if (assert.ok(true) !== undefined) throw new Error("assert true");
            let threw = false;
            try { assert.ok(false); } catch (e) { threw = e.message === "AssertionError: The expression was evaluated to a falsy value"; }
            if (!threw) throw new Error("assert false");
            const { EventEmitter } = require("events");
            function MyStream() { EventEmitter.call(this); }
            util.inherits(MyStream, EventEmitter);
            const stream = new MyStream();
            if (!(stream instanceof EventEmitter) || MyStream.super_ !== EventEmitter) throw new Error("inherits");
            const ac = new AbortController();
            let count = 0;
            ac.signal.addEventListener("abort", () => count++);
            ac.abort();
            if (!ac.signal.aborted || count !== 1 || ac.signal.reason.name !== "AbortError") throw new Error("abort");
            if (AbortSignal.abort("x").reason !== "x") throw new Error("abort static");
            let out = "", err = "";
            const Console = require("console").Console;
            const c = new Console({ stdout: { write(t) { out += t; return true; } }, stderr: { write(t) { err += t; return true; } } });
            c.log("log %s", "x");
            c.warn("warn");
            c.assert(false, "assert text");
            eq(out, "log x\n", "console stdout");
            eq(err, "warn\nassert text\n", "console stderr");
            "#
        );
    }

    #[test]
    fn buffer_blob_and_text_codecs() {
        run_source(
            r#"
            const { Buffer, Blob, File } = require("buffer");
            function eq(a, b, m) { if (a !== b) throw new Error(m + ": " + JSON.stringify(a) + " !== " + JSON.stringify(b)); }
            const buffer = Buffer.from("Hello, world!");
            eq(buffer.toString(), "Hello, world!", "buffer toString");
            eq(buffer.toString("base64"), "SGVsbG8sIHdvcmxkIQ==", "buffer base64");
            eq(buffer.toString("hex"), "48656c6c6f2c20776f726c6421", "buffer hex");
            eq(Buffer.alloc(8, "abc").toString(), "abcabcab", "alloc fill");
            eq(Buffer.concat([Buffer.from("Hello"), Buffer.from(" "), Buffer.from("World")]).toString(), "Hello World", "concat");
            const ab = new ArrayBuffer(5);
            const view = new Uint8Array(ab);
            view.set([1, 2, 3, 4, 5]);
            const a = Buffer.from(ab);
            const b = Buffer.from(view.subarray(1, 4));
            view.set([70, 71], 1);
            eq(a.toString(), "\u0001FG\u0004\u0005", "shared arraybuffer");
            eq(b.toString(), "FG\u0004", "shared subarray");
            const nb = Buffer.alloc(8);
            nb.writeInt32BE(0x11223344, 0);
            eq(nb.readInt32BE(0), 0x11223344, "numeric read write");
            nb.writeBigInt64BE(0x0102030405060708n, 0);
            eq(nb.readBigInt64BE(0), 0x0102030405060708n, "bigint read write");
            let threw = false;
            try { Buffer.from("aa", "nope"); } catch (e) { threw = e.message === "Unknown encoding: nope"; }
            if (!threw) throw new Error("unknown encoding");
            const blob = new Blob(["Hello, world!"], { type: "text/plain" });
            eq(blob.size, 13, "blob size");
            eq(blob.type, "text/plain", "blob type");
            eq(blob.slice(0, 5).size, 5, "blob slice");
            const file = new File(["content"], "a.txt", { type: "text/plain" });
            eq(file.name, "a.txt", "file name");
            if (!(file instanceof Blob)) throw new Error("file instanceof blob");
            const bom = new Uint8Array([0xef, 0xbb, 0xbf, 240, 159, 152, 132]);
            eq(new TextDecoder("utf8").decode(bom), "😄", "decoder bom");
            const encoded = new TextEncoder().encodeInto("🔥", new Uint8Array(4));
            eq(encoded.read, 2, "encodeInto read");
            eq(encoded.written, 4, "encodeInto written");
            let fatal = "";
            try { new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array([0xff])); } catch (e) { fatal = e.message; }
            eq(fatal, "invalid utf-8 sequence of 1 bytes from index 0", "decoder fatal");
            "#
        );
    }

    #[test]
    fn fs_sync_and_promises() {
        run_source(
            r#"
            const fs = require("fs");
            const path = require("path");
            const os = require("os");
            function eq(a, b, m) { if (a !== b) throw new Error(m + ": " + JSON.stringify(a) + " !== " + JSON.stringify(b)); }
            const dir = fs.mkdtempSync(path.join(os.tmpdir(), "es6-test-"));
            try {
                const file = path.join(dir, "a.txt");
                fs.writeFileSync(file, "hello");
                eq(fs.readFileSync(file, "Utf-8"), "hello", "readFileSync");
                const buf = fs.readFileSync(file);
                if (!Buffer.isBuffer(buf)) throw new Error("buffer result");
                eq(buf.toString("hex"), "68656c6c6f", "hex");
                const entries = fs.readdirSync(dir, { withFileTypes: true });
                eq(entries[0].name, "a.txt", "dirent name");
                eq(entries[0].parentPath, dir, "dirent parentPath");
                if (!entries[0].isFile()) throw new Error("dirent isFile");
                const sub = path.join(dir, "sub", "dir");
                fs.mkdirSync(sub, { recursive: true });
                if (!fs.statSync(sub).isDirectory()) throw new Error("mkdir recursive");
                fs.rmdirSync(sub, { recursive: true });
                fs.renameSync(file, path.join(dir, "b.txt"));
                eq(fs.readFileSync(path.join(dir, "b.txt"), "utf-8"), "hello", "rename");
            } finally {
                fs.rmSync(dir, { recursive: true, force: true });
            }
            let missing = "";
            try { fs.accessSync("fixtures/no-such-file"); } catch (e) { missing = e.message; }
            if (!/no such file or directory/i.test(missing)) throw new Error("access error: " + missing);
            "#
        );
    }

    #[test]
    fn timers_event_loop_runs_callbacks() {
        let runtime = Runtime::new().expect("runtime");
        runtime
            .eval("var order = []; setImmediate(() => order.push('immediate')); setTimeout(() => order.push('timeout'), 0);")
            .expect("schedule timers");
        runtime.run_event_loop().expect("event loop");
        assert!(eval_bool(
            &runtime,
            "order.length === 2 && order[0] === 'immediate' && order[1] === 'timeout'"
        ));
    }

    #[cfg(feature = "child_process")]
    #[test]
    fn child_process_spawn_exec_file() {
        let runtime = Runtime::new().expect("runtime");
        let script = if cfg!(windows) {
            r#"
            var childResult = "";
            var child = require("child_process").spawn("cmd", ["/c", "echo", "ok"]);
            child.stdout.on("data", (chunk) => { childResult += chunk.toString(); });
            var execResult = "";
            require("child_process").execFile("cmd", ["/c", "echo", "exec-ok"], (err, stdout) => {
                execResult = (err === null ? "" : "err:") + stdout;
            });
            "#
        } else {
            r#"
            var childResult = "";
            var child = require("child_process").spawn("sh", ["-c", "echo ok"]);
            child.stdout.on("data", (chunk) => { childResult += chunk.toString(); });
            var execResult = "";
            require("child_process").execFile("sh", ["-c", "echo exec-ok"], (err, stdout) => {
                execResult = (err === null ? "" : "err:") + stdout;
            });
            "#
        };
        runtime.eval(script).expect("spawn child");
        runtime.run_event_loop().expect("wait child");
        assert!(eval_bool(
            &runtime,
            "childResult.indexOf('ok') >= 0 && execResult.indexOf('exec-ok') >= 0"
        ));
    }

    #[test]
    fn blob_promise_and_performance() {
        let runtime = Runtime::new().expect("runtime");
        runtime
            .eval("var blobText = ''; new Blob(['blob text']).text().then((v) => { blobText = v; });")
            .expect("blob eval");
        runtime.run_jobs().expect("jobs");
        assert!(eval_bool(&runtime, "blobText === 'blob text'"));
        let perf = runtime
            .eval("typeof performance.now() === 'number' && performance.timeOrigin >= 0 && performance.toJSON().timeOrigin === performance.timeOrigin")
            .expect("performance");
        assert!(matches!(perf, JsValue::Bool(true)));
    }
}
