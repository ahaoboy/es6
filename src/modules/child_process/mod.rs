//! `child_process` module: `spawn`, `execFile` and `exec`.

use std::io::Read;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::gc::{Gc, GcRefCell};
use crate::object::{NativeData, ObjRef, ObjectKind, PropKey, Property};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;

pub(crate) struct ChildProcessEntry {
    id: u64,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    stdout_buffer: Arc<Mutex<Vec<u8>>>,
    stdout_position: usize,
    stderr_buffer: Arc<Mutex<Vec<u8>>>,
    stderr_position: usize,
    stdout_eof: Arc<AtomicBool>,
    stderr_eof: Arc<AtomicBool>,
    stdout_ended: bool,
    stderr_ended: bool,
    stdout_object: ObjRef,
    stderr_object: ObjRef,
    child_object: ObjRef,
    error: Option<String>,
    exited: bool,
    code: Option<i32>,
    signal: Option<String>,
    exit_emitted: bool,
    close_emitted: bool,
    killed_signal: Option<String>,
}

static NEXT_PROCESS_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn spawn_reader<R: Read + Send + 'static>(
    mut reader: R,
    buffer: Arc<Mutex<Vec<u8>>>,
    eof: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if let Ok(mut buffer) = buffer.lock() {
                        buffer.extend_from_slice(&chunk[..count]);
                    }
                }
            }
        }
        eof.store(true, Ordering::SeqCst);
    });
}

fn emitter_on(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    let event = shared::string_argument(realm, arguments, 0)?;
    let callback = crate::builtins::arg(arguments, 1);
    shared::add_listener(realm, &object, &event, callback)?;
    Ok(this.clone())
}

fn emitter_off(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    let event = shared::string_argument(realm, arguments, 0)?;
    let callback = crate::builtins::arg(arguments, 1);
    shared::remove_event_listener(realm, &object, &event, &callback)?;
    Ok(this.clone())
}

fn emitter_remove_all(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    if let Some(event) = arguments.first() {
        let event = crate::vm::to_string(realm, event.clone())?;
        shared::set_hidden(
            &object,
            &shared::event_key(&event),
            JsValue::Object(realm.array(Vec::new())),
        );
    }
    Ok(this.clone())
}

fn emitter_emit(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    let event = shared::string_argument(realm, arguments, 0)?;
    let rest = arguments.get(1..).unwrap_or(&[]);
    Ok(JsValue::Bool(shared::emit_event(
        realm, &object, &event, rest,
    )?))
}

fn install_emitter(realm: &mut Realm, object: &ObjRef) {
    shared::set_method(realm, object, "on", 2, emitter_on);
    shared::set_method(realm, object, "addListener", 2, emitter_on);
    shared::set_method(realm, object, "once", 2, emitter_on);
    shared::set_method(realm, object, "off", 2, emitter_off);
    shared::set_method(realm, object, "removeListener", 2, emitter_off);
    shared::set_method(realm, object, "removeAllListeners", 1, emitter_remove_all);
    shared::set_method(realm, object, "emit", 1, emitter_emit);
}

fn process_id(object: &ObjRef) -> Option<u64> {
    shared::get_hidden_number(object, "cp_id").map(|value| value as u64)
}

fn find_process(realm: &Realm, id: u64) -> Option<usize> {
    realm
        .processes
        .iter()
        .position(|entry| entry.id == id)
}

#[derive(Clone, Copy)]
enum StdioSpec {
    Pipe,
    Ignore,
    Inherit,
}

fn parse_stdio(spec: &str) -> Result<StdioSpec, String> {
    match spec {
        "pipe" => Ok(StdioSpec::Pipe),
        "ignore" => Ok(StdioSpec::Ignore),
        "inherit" => Ok(StdioSpec::Inherit),
        other => Err(format!(
            "Invalid stdio \"{other}\". Expected one of: pipe, ignore, inherit"
        )),
    }
}

fn stdio_from_spec(spec: StdioSpec) -> Stdio {
    match spec {
        StdioSpec::Pipe => Stdio::piped(),
        StdioSpec::Ignore => Stdio::null(),
        StdioSpec::Inherit => Stdio::inherit(),
    }
}

fn is_windows_builtin(program: &str) -> bool {
    let lower = program.to_ascii_lowercase();
    if lower.ends_with(".exe") || lower.ends_with(".cmd") || lower.ends_with(".bat") {
        return false;
    }
    matches!(
        lower.as_str(),
        "echo"
            | "dir"
            | "cd"
            | "chdir"
            | "copy"
            | "del"
            | "erase"
            | "move"
            | "ren"
            | "rename"
            | "set"
            | "ver"
            | "vol"
            | "mkdir"
            | "md"
            | "rmdir"
            | "rd"
            | "cls"
            | "type"
            | "color"
            | "title"
            | "start"
    )
}

fn write_stdin(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
    end: bool,
) -> JsResult<JsValue> {
    use std::io::Write;
    let object = shared::require_this(realm, this, "Writable")?;
    let id = process_id(&object).ok_or_else(|| realm.type_error("Invalid child process stream"))?;
    let data = if arguments.is_empty() || crate::builtins::arg(arguments, 0).is_undefined() {
        Vec::new()
    } else {
        shared::bytes_from_value(realm, crate::builtins::arg(arguments, 0))?
    };
    let write_result = if let Some(index) = find_process(realm, id) {
        let mut result = Ok(());
        if let Some(stdin) = realm.processes[index].stdin.as_mut() {
            if !data.is_empty()
                && let Err(error) = stdin.write_all(&data).and_then(|()| stdin.flush())
            {
                result = Err(error.to_string());
            }
            if end {
                realm.processes[index].stdin = None;
            }
        }
        result
    } else {
        Ok(())
    };
    write_result.map_err(|message| realm.error_object("Error", &message))?;
    Ok(JsValue::Bool(true))
}

fn stdin_write(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    write_stdin(realm, this, arguments, false)
}

fn stdin_end(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    write_stdin(realm, this, arguments, true)
}

fn child_kill(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "ChildProcess")?;
    let id = process_id(&object).ok_or_else(|| realm.type_error("Invalid child process"))?;
    let signal = arguments
        .first()
        .map(|value| crate::vm::to_string(realm, value.clone()))
        .transpose()?
        .unwrap_or_else(|| "SIGTERM".to_string());
    if let Some(index) = find_process(realm, id) {
        let entry = &mut realm.processes[index];
        if entry.exited || entry.child.is_none() {
            return Ok(JsValue::Bool(false));
        }
        entry.killed_signal = Some(if signal == "SIGKILL" {
            "SIGKILL".into()
        } else {
            signal
        });
        if let Some(child) = entry.child.as_mut() {
            let result = child.kill();
            return Ok(JsValue::Bool(result.is_ok()));
        }
    }
    Ok(JsValue::Bool(false))
}

type CommandConfig = (
    String,
    Vec<String>,
    Option<ObjRef>,
    StdioSpec,
    StdioSpec,
    StdioSpec,
);

fn configure_command(
    realm: &mut Realm,
    command_name: &str,
    arguments: &[JsValue],
) -> JsResult<CommandConfig> {
    let mut command_args = None;
    let mut options = None;
    let first_rest = arguments.get(1);
    let second_rest = arguments.get(2);
    if let Some(value) = first_rest {
        if let Some(object) = value.as_object() {
            let object_ref = object.to_ref();
            if object_ref.borrow().is_array() {
                let items = crate::vm::iterable_items(realm, value.clone())?;
                let mut args = Vec::with_capacity(items.len());
                for item in items {
                    args.push(crate::vm::to_string(realm, item)?);
                }
                command_args = Some(args);
                if let Some(JsValue::Object(options_object)) = second_rest {
                    options = Some(options_object.clone());
                }
            } else {
                options = Some(object_ref);
            }
        } else if !value.is_undefined() && !value.is_null() {
            // A string argument is a common Node shortcut for a single arg.
            command_args = Some(vec![crate::vm::to_string(realm, value.clone())?]);
            if let Some(JsValue::Object(options_object)) = second_rest {
                options = Some(options_object.clone());
            }
        }
    }
    let get_option = |realm: &mut Realm, name: &str| -> JsResult<Option<JsValue>> {
        let Some(options) = &options else {
            return Ok(None);
        };
        let key = PropKey::from(name);
        if !options.borrow().has_own(&key) {
            return Ok(None);
        }
        Ok(Some(crate::vm::get_value_property(
            realm,
            &JsValue::Object(options.clone()),
            &key,
        )?))
    };
    let shell_value = get_option(realm, "shell")?;
    let shell = match shell_value {
        Some(JsValue::String(shell)) => Some(shell.to_string()),
        Some(value) if crate::vm::to_boolean(&value) => {
            if cfg!(windows) {
                Some("cmd.exe".to_string())
            } else {
                Some("/bin/sh".to_string())
            }
        }
        _ => None,
    };
    let mut program = command_name.to_string();
    let mut final_args = command_args.unwrap_or_default();
    if let Some(shell) = shell {
        let mut joined = command_name.to_string();
        if !final_args.is_empty() {
            joined.push(' ');
            joined.push_str(&final_args.join(" "));
        }
        let shell_is_cmd = cfg!(windows)
            && (shell.to_ascii_lowercase().ends_with("cmd")
                || shell.to_ascii_lowercase().ends_with("cmd.exe"));
        program = shell;
        final_args = if shell_is_cmd {
            vec!["/d".into(), "/s".into(), "/c".into(), joined]
        } else {
            vec!["-c".into(), joined]
        };
    }
    let mut stdin = StdioSpec::Pipe;
    let mut stdout = StdioSpec::Pipe;
    let mut stderr = StdioSpec::Pipe;
    if let Some(stdio) = get_option(realm, "stdio")? {
        if let JsValue::String(kind) = &stdio {
            let spec = parse_stdio(kind.as_str())
                .map_err(|message| realm.type_error(message))?;
            stdin = spec;
            stdout = spec;
            stderr = spec;
        } else if let JsValue::Object(object) = &stdio
            && object.borrow().is_array()
        {
            let items = crate::vm::iterable_items(realm, stdio.clone())?;
            for (index, item) in items.into_iter().enumerate().take(3) {
                let spec = if item.is_nullish() {
                    StdioSpec::Pipe
                } else if let JsValue::String(kind) = &item {
                    parse_stdio(kind.as_str())
                        .map_err(|message| realm.type_error(message))?
                } else {
                    StdioSpec::Ignore
                };
                match index {
                    0 => stdin = spec,
                    1 => stdout = spec,
                    _ => stderr = spec,
                }
            }
        }
    }
    Ok((program, final_args, options, stdin, stdout, stderr))
}

fn apply_options(
    realm: &mut Realm,
    command: &mut Command,
    options: Option<&ObjRef>,
) -> JsResult<bool> {
    if let Some(options) = options {
        let get = |realm: &mut Realm, name: &str| -> JsResult<Option<JsValue>> {
            let key = PropKey::from(name);
            if !options.borrow().has_own(&key) {
                return Ok(None);
            }
            Ok(Some(crate::vm::get_value_property(
                realm,
                &JsValue::Object(options.clone()),
                &key,
            )?))
        };
        if let Some(cwd) = get(realm, "cwd")?
            && !cwd.is_undefined()
            && !cwd.is_null()
        {
            command.current_dir(crate::vm::to_string(realm, cwd)?);
        }
        if let Some(env) = get(realm, "env")?
            && let JsValue::Object(env) = env
        {
            command.env_clear();
            let keys = crate::vm::proxy::enumerable_own_keys_value(
                realm,
                &JsValue::Object(env.clone()),
            )?;
            for key in keys {
                let Some(name) = key.to_rc_string() else {
                    continue;
                };
                let value = crate::vm::get_value_property(
                    realm,
                    &JsValue::Object(env.clone()),
                    &key,
                )?;
                command.env(
                    name.to_string(),
                    crate::vm::to_string(realm, value)?,
                );
            }
        }
        if let Some(detached) = get(realm, "detached")?
            && crate::vm::to_boolean(&detached)
        {
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x00000008);
            }
        }
        if let Some(verbatim) = get(realm, "windowsVerbatimArguments")? {
            let _ = crate::vm::to_boolean(&verbatim);
        }
    }
    Ok(true)
}

fn create_process_object(
    realm: &mut Realm,
    id: u64,
    pid: Option<u32>,
) -> (ObjRef, ObjRef, ObjRef, ObjRef) {
    let stdout_object = realm.object();
    let stderr_object = realm.object();
    let stdin_object = realm.object();
    let child_object = realm.object();
    for object in [&stdout_object, &stderr_object, &stdin_object] {
        shared::set_hidden(object, "cp_id", JsValue::number(id as f64));
        install_emitter(realm, object);
    }
    shared::set_hidden(&child_object, "cp_id", JsValue::number(id as f64));
    install_emitter(realm, &child_object);
    shared::set_property(
        &child_object,
        "pid",
        pid.map_or(JsValue::Null, |pid| JsValue::number(pid as f64)),
    );
    shared::set_property(
        &child_object,
        "stdout",
        JsValue::Object(stdout_object.clone()),
    );
    shared::set_property(
        &child_object,
        "stderr",
        JsValue::Object(stderr_object.clone()),
    );
    shared::set_property(
        &child_object,
        "stdin",
        JsValue::Object(stdin_object.clone()),
    );
    shared::set_method(realm, &child_object, "kill", 1, child_kill);
    shared::set_method(realm, &stdin_object, "write", 3, stdin_write);
    shared::set_method(realm, &stdin_object, "end", 3, stdin_end);
    (child_object, stdout_object, stderr_object, stdin_object)
}

fn spawn_process(
    realm: &mut Realm,
    arguments: &[JsValue],
) -> JsResult<ObjRef> {
    let command_name = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    let (program, args, options, stdin_stdio, stdout_stdio, stderr_stdio) =
        configure_command(realm, &command_name, arguments)?;
    let mut build_command = |program: &str, args: &[String]| -> JsResult<Command> {
        let mut command = Command::new(program);
        command.args(args);
        command.stdin(stdio_from_spec(stdin_stdio));
        command.stdout(stdio_from_spec(stdout_stdio));
        command.stderr(stdio_from_spec(stderr_stdio));
        apply_options(realm, &mut command, options.as_ref())?;
        Ok(command)
    };
    let mut command = build_command(&program, &args)?;
    let id = NEXT_PROCESS_ID.fetch_add(1, Ordering::Relaxed);
    let mut error = None;
    let mut child = None;
    let mut stdin = None;
    let stdout_buffer = Arc::new(Mutex::new(Vec::new()));
    let stderr_buffer = Arc::new(Mutex::new(Vec::new()));
    let stdout_eof = Arc::new(AtomicBool::new(true));
    let stderr_eof = Arc::new(AtomicBool::new(true));
    let mut pid = None;
    let spawn_result = match command.spawn() {
        Err(failure)
            if cfg!(windows)
                && failure.kind() == std::io::ErrorKind::NotFound
                && is_windows_builtin(&program) =>
        {
            let line = if args.is_empty() {
                program.clone()
            } else {
                format!("{} {}", program, args.join(" "))
            };
            let fallback_args = vec!["/d".to_string(), "/s".to_string(), "/c".to_string(), line];
            let mut fallback = build_command("cmd.exe", &fallback_args)?;
            fallback.spawn()
        }
        other => other,
    };
    match spawn_result {
        Ok(mut process) => {
            pid = Some(process.id());
            if let Some(process_stdin) = process.stdin.take() {
                stdin = Some(process_stdin);
            }
            if let Some(process_stdout) = process.stdout.take() {
                stdout_eof.store(false, Ordering::SeqCst);
                spawn_reader(
                    process_stdout,
                    stdout_buffer.clone(),
                    stdout_eof.clone(),
                );
            }
            if let Some(process_stderr) = process.stderr.take() {
                stderr_eof.store(false, Ordering::SeqCst);
                spawn_reader(
                    process_stderr,
                    stderr_buffer.clone(),
                    stderr_eof.clone(),
                );
            }
            child = Some(process);
        }
        Err(spawn_error) => {
            error = Some(format!("Command failed: {spawn_error}"));
        }
    }
    let (child_object, stdout_object, stderr_object, _stdin_object) =
        create_process_object(realm, id, pid);
    realm.processes.push(ChildProcessEntry {
        id,
        child,
        stdin,
        stdout_buffer,
        stdout_position: 0,
        stderr_buffer,
        stderr_position: 0,
        stdout_eof,
        stderr_eof,
        stdout_ended: false,
        stderr_ended: false,
        stdout_object,
        stderr_object,
        child_object: child_object.clone(),
        error,
        exited: false,
        code: None,
        signal: None,
        exit_emitted: false,
        close_emitted: false,
        killed_signal: None,
    });
    Ok(child_object)
}

fn spawn_builtin(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    Ok(JsValue::Object(spawn_process(realm, arguments)?))
}

fn append_hidden_bytes(realm: &mut Realm, state: &ObjRef, key: &str, bytes: Vec<u8>) -> JsResult<()> {
    let mut values = match shared::get_hidden(state, key) {
        Some(JsValue::Object(array)) => array.borrow().array_items().unwrap_or_default(),
        _ => Vec::new(),
    };
    values.extend(bytes.into_iter().map(|byte| JsValue::Int(byte as i32)));
    let array = realm.array(values);
    shared::set_hidden(state, key, JsValue::Object(array));
    Ok(())
}

fn hidden_bytes(state: &ObjRef, key: &str) -> Vec<u8> {
    match shared::get_hidden(state, key) {
        Some(JsValue::Object(array)) => array
            .borrow()
            .array_items()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|value| value.as_number().map(|number| number as u8))
            .collect(),
        _ => Vec::new(),
    }
}

fn exec_data_listener(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    let (Some(JsValue::Object(state)), Some(key)) = (data.first(), data.get(1)) else {
        return Ok(JsValue::Undefined);
    };
    let key = key.as_string().map(|value| value.to_string()).unwrap_or_default();
    let bytes = shared::bytes_from_value(realm, crate::builtins::arg(arguments, 0))?;
    append_hidden_bytes(realm, state, &key, bytes)?;
    Ok(JsValue::Undefined)
}

fn exec_finish(
    realm: &mut Realm,
    arguments: &[JsValue],
    data: &[JsValue],
    is_error: bool,
) -> JsResult<JsValue> {
    let Some(JsValue::Object(state)) = data.first() else {
        return Ok(JsValue::Undefined);
    };
    if shared::get_hidden_bool(state, "done") {
        return Ok(JsValue::Undefined);
    }
    shared::set_hidden(state, "done", JsValue::Bool(true));
    let Some(callback) = data.get(1).cloned().filter(|value| value.is_function()) else {
        return Ok(JsValue::Undefined);
    };
    let stdout = hidden_bytes(state, "stdout");
    let stderr = hidden_bytes(state, "stderr");
    let error = if is_error {
        crate::builtins::arg(arguments, 0)
    } else {
        let code = crate::builtins::arg(arguments, 0);
        let code_number = code.as_number().map(|value| value as i32);
        match code_number {
            Some(code) if code != 0 => {
                let stderr_text = String::from_utf8_lossy(&stderr);
                let message = if stderr_text.trim().is_empty() {
                    format!("Command failed: {code}")
                } else {
                    format!("Command failed: {code}\n{stderr_text}")
                };
                let error = realm.error_object("Error", &message);
                if let JsValue::Object(object) = &error {
                    object
                        .borrow_mut()
                        .define("code", Property::data(JsValue::Int(code)));
                }
                error
            }
            _ => JsValue::Null,
        }
    };
    crate::vm::call_value(
        realm,
        callback,
        JsValue::Undefined,
        &[
            error,
            JsValue::string(String::from_utf8_lossy(&stdout).into_owned()),
            JsValue::string(String::from_utf8_lossy(&stderr).into_owned()),
        ],
    )?;
    Ok(JsValue::Undefined)
}

fn exec_close_listener(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    exec_finish(realm, arguments, data, false)
}

fn exec_error_listener(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    exec_finish(realm, arguments, data, true)
}

fn exec_file_builtin(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let mut arguments = arguments.to_vec();
    let callback = arguments
        .last()
        .cloned()
        .filter(|value| value.is_function())
        .ok_or_else(|| realm.type_error("callback must be a function"))?;
    arguments.pop();
    let child = spawn_process(realm, &arguments)?;
    let state = realm.object();
    shared::set_hidden(&state, "done", JsValue::Bool(false));
    shared::set_hidden(
        &state,
        "stdout",
        JsValue::Object(realm.array(Vec::new())),
    );
    shared::set_hidden(
        &state,
        "stderr",
        JsValue::Object(realm.array(Vec::new())),
    );
    let stdout = shared::get_property(realm, &JsValue::Object(child.clone()), "stdout")?;
    let stderr = shared::get_property(realm, &JsValue::Object(child.clone()), "stderr")?;
    if let JsValue::Object(stdout_object) = &stdout {
        let data: NativeData = Gc::new(GcRefCell::new(vec![
            JsValue::Object(state.clone()),
            JsValue::string("stdout"),
        ]));
        let listener = realm.native_function_data("", 1, data, exec_data_listener);
        shared::add_listener(realm, stdout_object, "data", listener)?;
    }
    if let JsValue::Object(stderr_object) = &stderr {
        let data: NativeData = Gc::new(GcRefCell::new(vec![
            JsValue::Object(state.clone()),
            JsValue::string("stderr"),
        ]));
        let listener = realm.native_function_data("", 1, data, exec_data_listener);
        shared::add_listener(realm, stderr_object, "data", listener)?;
    }
    let close_data: NativeData = Gc::new(GcRefCell::new(vec![
        JsValue::Object(state.clone()),
        callback.clone(),
    ]));
    let close_listener = realm.native_function_data("", 2, close_data, exec_close_listener);
    shared::add_listener(realm, &child, "close", close_listener)?;
    let error_data: NativeData = Gc::new(GcRefCell::new(vec![
        JsValue::Object(state.clone()),
        callback,
    ]));
    let error_listener = realm.native_function_data("", 1, error_data, exec_error_listener);
    shared::add_listener(realm, &child, "error", error_listener)?;
    Ok(JsValue::Object(child))
}

fn exec_builtin(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let callback = arguments
        .last()
        .cloned()
        .filter(|value| value.is_function())
        .ok_or_else(|| realm.type_error("callback must be a function"))?;
    let command = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    let options = match arguments.get(1) {
        Some(value) if value.is_object() => Some(value.clone()),
        _ => None,
    };
    let options_object = realm.object();
    shared::set_property(&options_object, "shell", JsValue::Bool(true));
    if let Some(JsValue::Object(options)) = &options {
        let keys = crate::vm::proxy::enumerable_own_keys_value(
            realm,
            &JsValue::Object(options.clone()),
        )?;
        for key in keys {
            let value = crate::vm::get_value_property(
                realm,
                &JsValue::Object(options.clone()),
                &key,
            )?;
            if let Some(name) = key.to_rc_string() {
                shared::set_property(&options_object, name.as_str(), value);
            }
        }
    }
    let command_value = JsValue::string(command);
    let options_value = JsValue::Object(options_object);
    let child = spawn_process(realm, &[command_value, options_value])?;
    let state = realm.object();
    shared::set_hidden(&state, "done", JsValue::Bool(false));
    shared::set_hidden(&state, "stdout", JsValue::Object(realm.array(Vec::new())));
    shared::set_hidden(&state, "stderr", JsValue::Object(realm.array(Vec::new())));
    let stdout = shared::get_property(realm, &JsValue::Object(child.clone()), "stdout")?;
    let stderr = shared::get_property(realm, &JsValue::Object(child.clone()), "stderr")?;
    if let JsValue::Object(stdout_object) = &stdout {
        let data: NativeData = Gc::new(GcRefCell::new(vec![
            JsValue::Object(state.clone()),
            JsValue::string("stdout"),
        ]));
        let listener = realm.native_function_data("", 1, data, exec_data_listener);
        shared::add_listener(realm, stdout_object, "data", listener)?;
    }
    if let JsValue::Object(stderr_object) = &stderr {
        let data: NativeData = Gc::new(GcRefCell::new(vec![
            JsValue::Object(state.clone()),
            JsValue::string("stderr"),
        ]));
        let listener = realm.native_function_data("", 1, data, exec_data_listener);
        shared::add_listener(realm, stderr_object, "data", listener)?;
    }
    let close_data: NativeData = Gc::new(GcRefCell::new(vec![
        JsValue::Object(state.clone()),
        callback.clone(),
    ]));
    let close_listener = realm.native_function_data("", 2, close_data, exec_close_listener);
    shared::add_listener(realm, &child, "close", close_listener)?;
    let error_data: NativeData = Gc::new(GcRefCell::new(vec![
        JsValue::Object(state),
        callback,
    ]));
    let error_listener = realm.native_function_data("", 1, error_data, exec_error_listener);
    shared::add_listener(realm, &child, "error", error_listener)?;
    Ok(JsValue::Object(child))
}

pub(crate) fn next_delay(realm: &Realm) -> Option<Duration> {
    if realm.processes.is_empty() {
        None
    } else {
        Some(Duration::from_millis(1))
    }
}

fn take_new_bytes(
    buffer: &Arc<Mutex<Vec<u8>>>,
    position: &mut usize,
) -> Vec<u8> {
    let guard = match buffer.lock() {
        Ok(guard) => guard,
        Err(_) => return Vec::new(),
    };
    if *position >= guard.len() {
        *position = guard.len();
        return Vec::new();
    }
    let bytes = guard[*position..].to_vec();
    *position = guard.len();
    bytes
}

fn poll_entry(realm: &mut Realm, entry: &mut ChildProcessEntry) -> JsResult<bool> {
    if let Some(error) = entry.error.take() {
        let error_value = realm.error_object("Error", &error);
        let emitted = shared::emit_event(
            realm,
            &entry.child_object,
            "error",
            std::slice::from_ref(&error_value),
        )?;
        if !emitted {
            return Err(error_value);
        }
        entry.exited = true;
        entry.code = None;
        entry.signal = None;
        entry.exit_emitted = true;
        entry.close_emitted = true;
        entry.stdout_ended = true;
        entry.stderr_ended = true;
        shared::emit_event(
            realm,
            &entry.child_object,
            "close",
            &[JsValue::Null, JsValue::Null],
        )?;
        return Ok(false);
    }
    let stdout_bytes = take_new_bytes(&entry.stdout_buffer, &mut entry.stdout_position);
    if !stdout_bytes.is_empty() {
        let value = shared::buffer_value(realm, stdout_bytes);
        shared::emit_event(
            realm,
            &entry.stdout_object,
            "data",
            &[value],
        )?;
    }
    let stderr_bytes = take_new_bytes(&entry.stderr_buffer, &mut entry.stderr_position);
    if !stderr_bytes.is_empty() {
        let value = shared::buffer_value(realm, stderr_bytes);
        shared::emit_event(
            realm,
            &entry.stderr_object,
            "data",
            &[value],
        )?;
    }
    if !entry.stdout_ended
        && entry.stdout_eof.load(Ordering::SeqCst)
        && entry.stdout_position >= entry.stdout_buffer.lock().map(|b| b.len()).unwrap_or(0)
    {
        entry.stdout_ended = true;
        shared::emit_event(realm, &entry.stdout_object, "end", &[])?;
    }
    if !entry.stderr_ended
        && entry.stderr_eof.load(Ordering::SeqCst)
        && entry.stderr_position >= entry.stderr_buffer.lock().map(|b| b.len()).unwrap_or(0)
    {
        entry.stderr_ended = true;
        shared::emit_event(realm, &entry.stderr_object, "end", &[])?;
    }
    if !entry.exited
        && let Some(child) = entry.child.as_mut()
    {
        match child.try_wait() {
            Ok(Some(status)) => {
                entry.exited = true;
                entry.stdin = None;
                let killed = entry.killed_signal.clone();
                entry.code = if killed.is_some() && !cfg!(windows) {
                    None
                } else {
                    status.code().or(if killed.is_some() { Some(1) } else { None })
                };
                entry.signal = if cfg!(windows) {
                    killed.or_else(|| Some("SIGKILL".to_string()))
                } else {
                    killed
                };
            }
            Ok(None) => {}
            Err(error) => {
                entry.exited = true;
                entry.error = Some(error.to_string());
                entry.code = None;
                entry.signal = None;
            }
        }
    }
    if entry.exited && !entry.exit_emitted {
        entry.exit_emitted = true;
        let code = entry.code.map_or(JsValue::Null, JsValue::Int);
        let signal = entry
            .signal
            .clone()
            .map_or(JsValue::Null, JsValue::string);
        shared::emit_event(
            realm,
            &entry.child_object,
            "exit",
            &[code.clone(), signal.clone()],
        )?;
    }
    if entry.exited
        && entry.exit_emitted
        && entry.stdout_ended
        && entry.stderr_ended
        && !entry.close_emitted
    {
        entry.close_emitted = true;
        let code = entry.code.map_or(JsValue::Null, JsValue::Int);
        let signal = entry
            .signal
            .clone()
            .map_or(JsValue::Null, JsValue::string);
        shared::emit_event(
            realm,
            &entry.child_object,
            "close",
            &[code, signal],
        )?;
        return Ok(false);
    }
    Ok(true)
}

pub(crate) fn poll(realm: &mut Realm) -> JsResult<()> {
    if realm.processes.is_empty() {
        return Ok(());
    }
    let entries = std::mem::take(&mut realm.processes);
    let mut remaining = Vec::with_capacity(entries.len());
    for mut entry in entries {
        if poll_entry(realm, &mut entry)? {
            remaining.push(entry);
        }
    }
    for entry in remaining {
        realm.processes.push(entry);
    }
    Ok(())
}

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let module = realm.object();
    shared::set_method(realm, &module, "spawn", 3, spawn_builtin);
    shared::set_method(realm, &module, "execFile", 3, exec_file_builtin);
    shared::set_method(realm, &module, "exec", 3, exec_builtin);
    let _ = ObjectKind::Ordinary;
    JsValue::Object(module)
}
