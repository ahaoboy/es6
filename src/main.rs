#![forbid(unsafe_code)]

use std::fmt;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use es6::{Context, Error as JsError, Function, JsValue, Runtime, Value};
use miette::{Diagnostic, LabeledSpan, NamedSource, Report, SourceCode};

/// A small ECMAScript engine with a QuickJS-style bytecode VM.
#[derive(Debug, Parser)]
#[command(name = "es6", version = es6::VERSION_STRING, about, long_about = None)]
struct Cli {
    /// Script file to execute. Reads stdin when omitted.
    #[arg(value_name = "FILE", conflicts_with = "eval")]
    file: Option<PathBuf>,

    /// Evaluate a source string instead of a file.
    #[arg(
        short = 'e',
        long = "eval",
        value_name = "CODE",
        conflicts_with = "file"
    )]
    eval: Option<String>,

    /// Do not print the result of a top-level expression.
    #[arg(short = 'q', long = "quiet")]
    quiet: bool,

    /// Evaluate the input as an ES module (`import`/`export`).
    #[arg(short = 'm', long = "module")]
    module: bool,

    /// Start an interactive REPL after the script, or use REPL mode for stdin.
    #[arg(short = 'i', long = "interactive")]
    interactive: bool,

    /// Check syntax and compilation without executing the program.
    #[arg(short = 'c', long = "check", conflicts_with = "interactive")]
    check: bool,

    /// Arguments passed to the script in globalThis.scriptArgs.
    #[arg(
        value_name = "ARGS",
        trailing_var_arg = true,
        allow_hyphen_values = true
    )]
    args: Vec<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    // The interpreter uses the native stack for JS calls, like QuickJS'
    // explicit stack limit; give deeply recursive programs the same headroom
    // a standalone qjs build has.
    match std::thread::Builder::new()
        .name("es6".into())
        .stack_size(es6::DEFAULT_STACK_SIZE)
        .spawn(move || run_main(cli))
    {
        Ok(handle) => handle.join().unwrap_or(ExitCode::FAILURE),
        Err(error) => {
            eprintln!("failed to start interpreter thread: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run_main(cli: Cli) -> ExitCode {
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(report) => {
            eprintln!("{report:?}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> miette::Result<()> {
    let Cli {
        file,
        eval,
        quiet,
        module,
        interactive,
        check,
        args,
    } = cli;

    let stdin_is_terminal = io::stdin().is_terminal();
    let interactive = interactive || (file.is_none() && eval.is_none() && stdin_is_terminal);
    let module_by_extension = module
        || file
            .as_ref()
            .and_then(|path| path.extension())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("mjs"));
    let mut script_args = Vec::new();

    let input = match (eval, file) {
        (Some(source), _) => Some((source, "<eval>".to_string())),
        (None, Some(path)) => {
            let name = path.display().to_string();
            script_args.push(name.clone());
            let source = std::fs::read_to_string(&path)
                .map_err(|error| miette::miette!("failed to read {name}: {error}"))?;
            Some((source, name))
        }
        (None, None) if interactive => None,
        (None, None) => {
            let mut source = String::new();
            io::stdin()
                .read_to_string(&mut source)
                .map_err(|error| miette::miette!("failed to read stdin: {error}"))?;
            Some((source, "<stdin>".to_string()))
        }
    };
    script_args.extend(args);

    let module = module_by_extension
        || input
            .as_ref()
            .is_some_and(|(source, _)| source_is_module(source));

    if check {
        let Some((source, name)) = input else {
            return Err(miette::miette!(
                "--check requires a script file, --eval, or piped stdin"
            ));
        };
        return check_source(&source, &name, module);
    }

    let runtime = Runtime::new().map_err(|error| miette::miette!("{error}"))?;
    let context = runtime.context();
    install_script_args(&context, &script_args)?;

    if let Some((source, name)) = input {
        let value = if module {
            context
                .eval_module(&name, &source)
                .map(|_| JsValue::Undefined)
                .map_err(|error| Report::new(JsDiagnostic::new(error, &name, source.clone())))?
        } else {
            context
                .eval(&source)
                .map_err(|error| Report::new(JsDiagnostic::new(error, &name, source.clone())))?
        };

        #[cfg(any(feature = "timers", feature = "child_process"))]
        context
            .run_event_loop()
            .map_err(|error| Report::new(JsDiagnostic::new(error, &name, source.clone())))?;

        if !quiet && !matches!(value, JsValue::Undefined) && source_is_expression(&source) {
            let text = context
                .to_string(&value)
                .map_err(|error| Report::new(JsDiagnostic::new(error, &name, source.clone())))?;
            println!("{text}");
        }
    }

    if interactive {
        run_repl(&context, quiet)?;
    }

    Ok(())
}

fn install_script_args(context: &Context, values: &[String]) -> miette::Result<()> {
    context
        .with(|ctx| -> es6::Result<()> {
            let array = ctx.array();
            for value in values {
                array.push(value.as_str())?;
            }
            ctx.globals().set("scriptArgs", array)?;
            Ok(())
        })
        .map_err(|error| miette::miette!("{error}"))
}

fn check_source(source: &str, name: &str, module: bool) -> miette::Result<()> {
    let mut program = es6::parser::parse(source).map_err(|error| {
        Report::new(JsDiagnostic::new(
            parse_error(error),
            name,
            source.to_string(),
        ))
    })?;
    let result = if module {
        es6::compiler::compile_module(&mut program)
    } else {
        es6::compiler::compile_program(&program)
    };
    result.map(|_| ()).map_err(|error| {
        Report::new(JsDiagnostic::new(
            parse_error(error),
            name,
            source.to_string(),
        ))
    })
}

fn parse_error(error: es6::parser::ParseError) -> JsError {
    if error.offset > 0 || error.line > 0 {
        JsError::syntax(error.message, error.offset, error.line, error.column)
    } else {
        JsError::message(error.to_string())
    }
}

fn run_repl(context: &Context, quiet: bool) -> miette::Result<()> {
    let _ = ctrlc::set_handler(|| std::process::exit(0));

    let should_exit = Arc::new(AtomicBool::new(false));
    let should_exit_clone = should_exit.clone();
    context
        .with(|ctx| -> es6::Result<()> {
            ctx.globals().set(
                "exit",
                Function::new(ctx, move || {
                    should_exit_clone.store(true, Ordering::Relaxed);
                })?,
            )?;
            Ok(())
        })
        .map_err(|error| miette::miette!("{error}"))?;

    let stdin_is_terminal = io::stdin().is_terminal();
    let mut input = io::stdin().lock();

    loop {
        if should_exit.load(Ordering::Relaxed) {
            break;
        }

        print!("> ");
        io::stdout()
            .flush()
            .map_err(|error| miette::miette!("failed to flush stdout: {error}"))?;

        let mut line = String::new();
        let read = input
            .read_line(&mut line)
            .map_err(|error| miette::miette!("failed to read stdin: {error}"))?;
        if read == 0 {
            if stdin_is_terminal {
                println!();
            }
            break;
        }
        if line.trim().is_empty() {
            continue;
        }

        let result = context.with(|ctx| -> miette::Result<()> {
            let value = ctx
                .eval::<Value, _>(line.as_str())
                .map_err(|error| Report::new(JsDiagnostic::new(error, "<repl>", line.clone())))?;
            if !quiet && !value.is_undefined() {
                let text = ctx.to_string(&value).map_err(|error| {
                    Report::new(JsDiagnostic::new(error, "<repl>", line.clone()))
                })?;
                println!("{text}");
            }
            Ok(())
        });
        if let Err(report) = result {
            eprintln!("{report:?}");
        }

        if !should_exit.load(Ordering::Relaxed) {
            #[cfg(any(feature = "timers", feature = "child_process"))]
            if let Err(error) = context.run_event_loop() {
                eprintln!(
                    "{:?}",
                    Report::new(JsDiagnostic::new(error, "<repl>", line.clone()))
                );
            }
        }
    }

    Ok(())
}

fn source_is_module(source: &str) -> bool {
    let Ok(program) = es6::parser::parse(source) else {
        return false;
    };
    program.list(program.body).iter().any(|statement| {
        matches!(
            program.stmt_kind(*statement),
            es6::ast::StmtKind::Import(_) | es6::ast::StmtKind::Export(_)
        )
    })
}

fn source_is_expression(source: &str) -> bool {
    let Ok(program) = es6::parser::parse(source) else {
        return false;
    };
    let body = program.list(program.body);
    matches!(
        body,
        [statement] if matches!(program.stmt_kind(*statement), es6::ast::StmtKind::Expr(_))
    )
}

#[derive(Debug)]
struct JsDiagnostic {
    message: String,
    source: NamedSource<String>,
    source_len: usize,
    offset: Option<usize>,
}

impl JsDiagnostic {
    fn new(error: JsError, name: &str, source: String) -> Self {
        let source_len = source.len();
        Self {
            message: error.to_string(),
            source: NamedSource::new(name, source),
            source_len,
            offset: error.offset(),
        }
    }
}

impl fmt::Display for JsDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for JsDiagnostic {}

impl Diagnostic for JsDiagnostic {
    fn code<'a>(&'a self) -> Option<Box<dyn fmt::Display + 'a>> {
        Some(Box::new("es6::eval"))
    }

    fn source_code(&self) -> Option<&dyn SourceCode> {
        Some(&self.source)
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        let offset = self
            .offset
            .map(|offset| offset.min(self.source_len.saturating_sub(1)))?;
        Some(Box::new(std::iter::once(LabeledSpan::at_offset(
            offset,
            "error here",
        ))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_es_module_syntax() {
        assert!(source_is_module(
            "import * as fs from 'fs';\nexport function ssh() { return fs; }"
        ));
        assert!(source_is_module("export default 1;"));
        assert!(!source_is_module("console.log('export');"));
        assert!(!source_is_module("function f() { return 'import'; }"));
    }
}
