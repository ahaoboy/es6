//! `console` module: the global console and a configurable `Console` class.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::time::Instant;

use crate::object::{Object, Property};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;

thread_local! {
    static COUNTERS: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
    static TIMERS: RefCell<HashMap<String, Instant>> = RefCell::new(HashMap::new());
}

fn label(realm: &mut Realm, arguments: &[JsValue]) -> JsResult<String> {
    let value = crate::builtins::arg(arguments, 0);
    if value.is_undefined() {
        Ok("default".to_string())
    } else {
        crate::vm::to_string(realm, value)
    }
}

fn stream_write(
    realm: &mut Realm,
    console: &JsValue,
    stream: &str,
    text: &str,
) -> JsResult<()> {
    if let Some(object) = console.as_object() {
        let reference = object.to_ref();
        if let Some(stream_value) = shared::get_hidden(&reference, stream)
            && stream_value.is_object()
        {
            let write = shared::get_property(realm, &stream_value, "write")?;
            if write.is_function() {
                crate::vm::call_value(
                    realm,
                    write,
                    stream_value,
                    &[JsValue::string(text)],
                )?;
                return Ok(());
            }
        }
    }
    if stream == "stderr" {
        eprint!("{text}");
        let _ = std::io::stderr().flush();
    } else {
        print!("{text}");
        let _ = std::io::stdout().flush();
    }
    Ok(())
}

fn write_line(
    realm: &mut Realm,
    this: &JsValue,
    stream: &str,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let mut text = shared::format::format_values(realm, arguments)?;
    text.push('\n');
    stream_write(realm, this, stream, &text)?;
    Ok(JsValue::Undefined)
}

fn log(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    write_line(realm, this, "stdout", arguments)
}

fn warn(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    write_line(realm, this, "stderr", arguments)
}

fn assert(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let condition = crate::builtins::arg(arguments, 0);
    if crate::vm::to_boolean(&condition) {
        return Ok(JsValue::Undefined);
    }
    let rest = arguments.get(1..).unwrap_or(&[]);
    if rest.is_empty() {
        stream_write(realm, this, "stderr", "Assertion failed\n")?;
    } else {
        write_line(realm, this, "stderr", rest)?;
    }
    Ok(JsValue::Undefined)
}

fn clear(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    stream_write(realm, this, "stdout", "\x1b[1;1H\x1b[0J")?;
    Ok(JsValue::Undefined)
}

fn count(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let label = label(realm, arguments)?;
    let value = COUNTERS.with(|counters| {
        let mut counters = counters.borrow_mut();
        let value = counters.entry(label.clone()).or_insert(0);
        *value += 1;
        *value
    });
    let mut text = format!("{label}: {value}\n");
    stream_write(realm, this, "stdout", &text)?;
    text.clear();
    Ok(JsValue::Undefined)
}

fn count_reset(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let label = label(realm, arguments)?;
    COUNTERS.with(|counters| {
        counters.borrow_mut().remove(&label);
    });
    Ok(JsValue::Undefined)
}

fn time(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let label = label(realm, arguments)?;
    TIMERS.with(|timers| {
        timers
            .borrow_mut()
            .entry(label)
            .or_insert_with(Instant::now);
    });
    Ok(JsValue::Undefined)
}

fn time_log(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let label = label(realm, arguments)?;
    let elapsed = TIMERS.with(|timers| {
        timers
            .borrow()
            .get(&label)
            .map(|start| start.elapsed().as_millis())
    });
    let Some(elapsed) = elapsed else {
        return Ok(JsValue::Undefined);
    };
    let rest = arguments.get(1..).unwrap_or(&[]);
    let mut text = format!("{label}: {elapsed}ms");
    if !rest.is_empty() {
        text.push(' ');
        text.push_str(&shared::format::format_values(realm, rest)?);
    }
    text.push('\n');
    stream_write(realm, this, "stdout", &text)?;
    Ok(JsValue::Undefined)
}

fn time_end(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let label = label(realm, arguments)?;
    let elapsed = TIMERS.with(|timers| {
        timers
            .borrow_mut()
            .remove(&label)
            .map(|start| start.elapsed().as_millis())
    });
    if let Some(elapsed) = elapsed {
        let text = format!("{label}: {elapsed}ms\n");
        stream_write(realm, this, "stdout", &text)?;
    }
    Ok(JsValue::Undefined)
}

fn constructor(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = match shared::hidden_object(this) {
        Some(object) if !object.borrow().is_function() => object,
        _ => {
            let object = realm.object();
            if let Some(prototype) = shared::get_property(
                realm,
                &realm.global_get("console"),
                "Console",
            )?
            .as_object()
            .and_then(|constructor| constructor.get("prototype").as_object())
            {
                object.borrow_mut().set_proto(Some(prototype.to_ref()));
            }
            object
        }
    };
    if let Some(JsValue::Object(options)) = arguments.first() {
        let stdout = options
            .borrow()
            .get_own_value(&crate::object::PropKey::from("stdout"));
        if let Some(stdout) = stdout {
            shared::set_hidden(&object, "stdout", stdout);
        }
        let stderr = options
            .borrow()
            .get_own_value(&crate::object::PropKey::from("stderr"));
        if let Some(stderr) = stderr {
            shared::set_hidden(&object, "stderr", stderr);
        }
    }
    Ok(JsValue::Object(object))
}

pub(crate) fn install(realm: &mut Realm) {
    let (console_class, prototype) =
        shared::make_class(realm, "Console", 1, constructor);
    let prototype_ref = prototype.clone();
    shared::set_method(realm, &prototype_ref, "log", 0, log);
    shared::set_method(realm, &prototype_ref, "info", 0, log);
    shared::set_method(realm, &prototype_ref, "debug", 0, log);
    shared::set_method(realm, &prototype_ref, "trace", 0, log);
    shared::set_method(realm, &prototype_ref, "warn", 0, warn);
    shared::set_method(realm, &prototype_ref, "error", 0, warn);
    shared::set_method(realm, &prototype_ref, "assert", 1, assert);
    shared::set_method(realm, &prototype_ref, "clear", 0, clear);
    shared::set_method(realm, &prototype_ref, "count", 0, count);
    shared::set_method(realm, &prototype_ref, "countReset", 0, count_reset);
    shared::set_method(realm, &prototype_ref, "time", 0, time);
    shared::set_method(realm, &prototype_ref, "timeLog", 1, time_log);
    shared::set_method(realm, &prototype_ref, "timeEnd", 0, time_end);
    shared::set_method(realm, &prototype_ref, "dir", 1, log);
    shared::define_to_string_tag(realm, &prototype_ref, "console");

    let existing = realm.global_get("console");
    let console = match existing {
        JsValue::Object(object) => object,
        _ => realm.object(),
    };
    console.borrow_mut().set_proto(Some(prototype_ref));
    // Own methods are kept for compatibility with the previous builtin
    // console object and to allow destructuring methods.
    for (name, length, function) in [
        ("log", 0u32, log as fn(&mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue>),
        ("info", 0, log),
        ("debug", 0, log),
        ("trace", 0, log),
        ("warn", 0, warn),
        ("error", 0, warn),
        ("assert", 1, assert),
        ("clear", 0, clear),
        ("count", 0, count),
        ("countReset", 0, count_reset),
        ("time", 0, time),
        ("timeLog", 1, time_log),
        ("timeEnd", 0, time_end),
        ("dir", 1, log),
    ] {
        shared::set_method(realm, &console, name, length, function);
    }
    if let JsValue::Object(class_object) = &console_class {
        console.borrow_mut().define(
            "Console",
            Property::data(JsValue::Object(class_object.clone())),
        );
    }
    let global = realm.global.clone();
    Object::from_ref(global).set("console", JsValue::Object(console));
}

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    realm.global_get("console")
}
