//! A minimal REPL built with the embedding API.
//! Press Ctrl+C or call `exit()` to quit.
//!
//! Run with:
//!
//! ```sh
//! cargo run --example repl
//! ```

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use es6::{Function, Object, Result, Value};

fn print(text: String) {
    println!("{text}");
}

fn main() {
    // Exit immediately on Ctrl+C, even while blocked reading stdin.
    let _ = ctrlc::set_handler(|| std::process::exit(0));

    if let Err(error) = es6::run(repl) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn repl() -> Result<()> {
    let runtime = es6::Runtime::new()?;
    let should_exit = Arc::new(AtomicBool::new(false));

    runtime.context().with(|ctx| -> Result<()> {
        let globals = ctx.globals();
        let should_exit_clone = should_exit.clone();

        globals.set("__print", Function::new(ctx, print)?.with_name("__print")?)?;
        globals.set(
            "exit",
            Function::new(ctx, move || {
                should_exit_clone.store(true, Ordering::Relaxed);
            })?,
        )?;

        ctx.eval::<(), _>(
            r#"
globalThis.console = {
    log(...values) {
        globalThis.__print(values.join(" "));
    }
};
"#,
        )?;

        let console: Object = globals.get("console")?;
        let js_log: Function = console.get("log")?;

        loop {
            if should_exit.load(Ordering::Relaxed) {
                break;
            }

            print!("> ");
            std::io::stdout()
                .flush()
                .map_err(|error| es6::Error::message(error.to_string()))?;

            let mut input = String::new();
            if std::io::stdin()
                .read_line(&mut input)
                .map_err(|error| es6::Error::message(error.to_string()))?
                == 0
            {
                break;
            }

            let result = ctx
                .eval::<Value, _>(input.as_str())
                .and_then(|value| js_log.call::<(Value<'_>,), ()>((value,)));

            if let Err(error) = result {
                println!("{error}");
            }
        }

        Ok(())
    })
}
