//! Read `~/package.json` with only the `fs`, `path` and `os` host modules.
//!
//! Prints `name version`, or `null` when the file is missing/unreadable or
//! does not contain both fields. Run with:
//!
//! ```sh
//! cargo run --example pkg
//! ```

use es6::Result;

const PKG_MODULE: &str = r#"
import fs from "fs";
import path from "path";
import os from "os";

const file = path.join(os.homedir(), "package.json");
let result = null;
try {
    const pkg = JSON.parse(fs.readFileSync(file, "utf8"));
    if (pkg && pkg.name != null && pkg.version != null) {
        result = pkg.name + " " + pkg.version;
    }
} catch (_) {
    result = null;
}
export default result;
"#;

fn main() {
    if let Err(error) = es6::run(pkg) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn pkg() -> Result<()> {
    let runtime = es6::Runtime::new()?;
    let ctx = runtime.context();
    let exports = ctx.eval_module("pkg", PKG_MODULE)?;
    let value = exports.get("default");
    if value.is_null() {
        println!("null");
    } else {
        println!("{}", ctx.to_string(&value)?);
    }
    Ok(())
}
