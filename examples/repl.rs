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
    interrupt::install();
    if let Err(error) = es6::run(repl) {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod interrupt {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
        fn ExitProcess(exit_code: u32) -> !;
    }

    unsafe extern "system" fn handler(ctrl_type: u32) -> i32 {
        // CTRL_C_EVENT = 0, CTRL_BREAK_EVENT = 1.
        if ctrl_type <= 1 {
            unsafe { ExitProcess(0) }
        } else {
            0
        }
    }

    pub fn install() {
        unsafe {
            SetConsoleCtrlHandler(Some(handler), 1);
        }
    }
}

#[cfg(unix)]
mod interrupt {
    const SIGINT: i32 = 2;

    unsafe extern "C" {
        fn signal(signal: i32, handler: extern "C" fn(i32)) -> usize;
        fn _exit(status: i32);
    }

    extern "C" fn handler(_signal: i32) {
        // `_exit` is async-signal-safe, unlike `std::process::exit`.
        unsafe { _exit(0) };
    }

    pub fn install() {
        unsafe {
            signal(SIGINT, handler);
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod interrupt {
    pub fn install() {}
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
