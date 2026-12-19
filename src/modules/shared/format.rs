//! Node/LLRT-style formatting used by `util.format` and `console`.
#![allow(dead_code)]

use std::collections::HashSet;

use crate::object::{ObjectKind, ObjRef, PropKey, PromiseState};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

const MAX_EXPANSION_DEPTH: usize = 4;
const MAX_INDENTATION_LEVEL: usize = 4;
const INDENTATION_LOOKUP: [&str; MAX_INDENTATION_LEVEL + 1] =
    ["", "  ", "    ", "        ", "                "];
const CIRCULAR: &str = "[Circular]";
const CUSTOM_INSPECT_DESCRIPTION: &str = "nodejs.util.inspect.custom";

pub(crate) fn format_values(realm: &mut Realm, values: &[JsValue]) -> JsResult<String> {
    if values.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::new();
    let mut arg_index = 0usize;
    if values.len() > 1
        && let JsValue::String(format) = &values[0]
    {
        let mut chars = format.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch != '%' {
                out.push(ch);
                continue;
            }
            let Some(&spec) = chars.peek() else {
                out.push('%');
                break;
            };
            if arg_index >= values.len() - 1 {
                out.push('%');
                continue;
            }
            match spec {
                '%' => {
                    chars.next();
                    out.push('%');
                }
                'c' => {
                    chars.next();
                }
                's' | 'd' | 'i' | 'f' | 'j' | 'o' | 'O' => {
                    chars.next();
                    let value = values[arg_index + 1].clone();
                    arg_index += 1;
                    match spec {
                        's' => out.push_str(&format_string_value(realm, &value)?),
                        'd' | 'f' => {
                            let number =
                                crate::vm::to_number(realm, value).unwrap_or(f64::NAN);
                            out.push_str(&crate::coerce::format_number(number));
                        }
                        'i' => {
                            let number =
                                crate::vm::to_number(realm, value).unwrap_or(f64::NAN);
                            if number.is_nan() || number.is_infinite() {
                                out.push_str("NaN");
                            } else {
                                out.push_str(&format!("{}", number.trunc() as i128));
                            }
                        }
                        'j' => {
                            match crate::builtins::json::stringify(
                                realm,
                                &JsValue::Undefined,
                                &[value],
                            ) {
                                Ok(JsValue::String(text)) => out.push_str(text.as_str()),
                                Ok(_) => out.push_str("undefined"),
                                Err(_) => out.push_str("[Circular]"),
                            }
                        }
                        'o' | 'O' => {
                            let mut seen = HashSet::new();
                            out.push_str(&inspect_raw(
                                realm,
                                &value,
                                0,
                                &mut seen,
                                true,
                            )?);
                        }
                        _ => unreachable!(),
                    }
                }
                _ => {
                    chars.next();
                    out.push('%');
                    out.push(spec);
                }
            }
        }
        // Remaining arguments are appended separated by spaces; strings are
        // inserted raw like `util.format` documents.
        for value in values.iter().skip(arg_index + 1) {
            out.push(' ');
            if let JsValue::String(text) = value {
                out.push_str(text.as_str());
            } else {
                let mut seen = HashSet::new();
                out.push_str(&inspect_raw(realm, value, 0, &mut seen, true)?);
            }
        }
        return Ok(out);
    }

    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            out.push(' ');
        }
        let mut seen = HashSet::new();
        match value {
            JsValue::String(text) => out.push_str(text.as_str()),
            _ => out.push_str(&inspect_raw(realm, value, 0, &mut seen, true)?),
        }
    }
    Ok(out)
}

fn format_string_value(realm: &mut Realm, value: &JsValue) -> JsResult<String> {
    match value {
        JsValue::String(text) => Ok(text.to_string()),
        JsValue::Symbol(id) => {
            let description = realm.symbol_description(*id);
            if description.is_empty() {
                Ok("Symbol()".into())
            } else {
                Ok(format!("Symbol({description})"))
            }
        }
        _ => crate::vm::to_string(realm, value.clone()),
    }
}

pub(crate) fn inspect_value(
    realm: &mut Realm,
    value: &JsValue,
    quote_root_string: bool,
) -> JsResult<String> {
    let mut seen = HashSet::new();
    inspect_raw(realm, value, 0, &mut seen, quote_root_string)
}

fn inspect_raw(
    realm: &mut Realm,
    value: &JsValue,
    depth: usize,
    seen: &mut HashSet<usize>,
    quote_string: bool,
) -> JsResult<String> {
    match value {
        JsValue::Undefined => Ok("undefined".into()),
        JsValue::Null => Ok("null".into()),
        JsValue::Bool(flag) => Ok(flag.to_string()),
        JsValue::Int(number) => Ok(number.to_string()),
        JsValue::Float(number) => {
            if *number == 0.0 && number.is_sign_negative() {
                Ok("-0".into())
            } else {
                Ok(crate::coerce::format_number(*number))
            }
        }
        JsValue::String(text) => {
            if quote_string {
                Ok(format!("'{}'", escape_string(text.as_str())))
            } else {
                Ok(text.to_string())
            }
        }
        JsValue::Symbol(id) => {
            let description = realm.symbol_description(*id);
            if description.is_empty() {
                Ok("Symbol()".into())
            } else {
                Ok(format!("Symbol({description})"))
            }
        }
        JsValue::BigInt(value) => Ok(format!("{}n", value.to_decimal_string())),
        JsValue::Object(object) => inspect_object(realm, object, depth, seen),
    }
}

fn object_id(object: &ObjRef) -> usize {
    object.as_ref() as *const crate::gc::GcRefCell<crate::object::ObjectData> as usize
}

fn inspect_object(
    realm: &mut Realm,
    object: &ObjRef,
    depth: usize,
    seen: &mut HashSet<usize>,
) -> JsResult<String> {
    let id = object_id(object);
    if !seen.insert(id) {
        return Ok(CIRCULAR.into());
    }
    let result = inspect_object_inner(realm, object, depth, seen);
    seen.remove(&id);
    result
}

fn inspect_object_inner(
    realm: &mut Realm,
    object: &ObjRef,
    depth: usize,
    seen: &mut HashSet<usize>,
) -> JsResult<String> {
    let is_error = object.borrow().is_error();
    if is_error {
        return inspect_error(realm, object, depth);
    }

    // Custom inspection hook (`util.inspect.custom`).
    let custom_symbol = realm.well_known_symbol(CUSTOM_INSPECT_DESCRIPTION);
    let custom = crate::vm::get_value_property(
        realm,
        &JsValue::Object(object.clone()),
        &PropKey::Symbol(custom_symbol),
    )?;
    if !custom.is_undefined() && !custom.is_null() {
        if custom.is_function() {
            let result = crate::vm::call_value(
                realm,
                custom,
                JsValue::Object(object.clone()),
                &[JsValue::number(depth as f64)],
            )?;
            match result {
                JsValue::String(text) => return Ok(text.to_string()),
                JsValue::Object(result_object) if !crate::gc::Gc::ptr_eq(&result_object, object) => {
                    return inspect_plain_object(realm, &result_object, depth, seen);
                }
                _ => {}
            }
        } else if let JsValue::Object(custom_object) = custom {
            return inspect_plain_object(realm, &custom_object, depth, seen);
        }
    }

    inspect_plain_object(realm, object, depth, seen)
}

fn inspect_plain_object(
    realm: &mut Realm,
    object: &ObjRef,
    depth: usize,
    seen: &mut HashSet<usize>,
) -> JsResult<String> {
    enum Kind {
        Function { name: String, is_class: bool },
        Array(Vec<JsValue>),
        Date(f64),
        RegExp(String, String),
        Promise(PromiseState, JsValue),
        TypedArray(String, Vec<JsValue>),
        Other,
    }
    let kind = {
        let data = object.borrow();
        match &data.kind {
            ObjectKind::Function(function) => {
                let name = data
                    .get_own_value(&PropKey::from("name"))
                    .and_then(|value| value.as_string().map(|text| text.to_string()))
                    .unwrap_or_else(|| function.name.to_string());
                let is_class = data
                    .get_own_value(&PropKey::from("\0llrt_class"))
                    .is_some_and(|value| crate::vm::to_boolean(&value))
                    || data
                        .get_own(&crate::object::prototype_key())
                        .is_some_and(|property| {
                            !property.writable() && !property.is_accessor()
                        });
                Kind::Function { name, is_class }
            }
            ObjectKind::Array(array) => Kind::Array(
                array
                    .items
                    .iter()
                    .map(|item| item.clone().unwrap_or(JsValue::Undefined))
                    .collect(),
            ),
            ObjectKind::Date(value) => Kind::Date(*value),
            ObjectKind::RegExp(regexp) => {
                Kind::RegExp(regexp.source.clone(), regexp.flags.clone())
            }
            ObjectKind::Promise(promise) => {
                Kind::Promise(promise.state, promise.value.clone())
            }
            ObjectKind::TypedArray(array) => Kind::TypedArray(
                array.kind.name().to_string(),
                array.values(),
            ),
            _ => Kind::Other,
        }
    };
    match kind {
        Kind::Function { name, is_class } => {
            let display = if name.is_empty() || name == "<anonymous>" {
                "(anonymous)".to_string()
            } else {
                name
            };
            if is_class {
                Ok(format!("[class: {display}]"))
            } else {
                Ok(format!("[function: {display}]"))
            }
        }
        Kind::Date(value) => {
            if value.is_finite() {
                Ok(crate::coerce::format_date(value))
            } else {
                Ok("Invalid Date".into())
            }
        }
        Kind::RegExp(source, flags) => Ok(format!("/{source}/{flags}")),
        Kind::Array(items) => {
            inspect_array_like(realm, None, &items, depth, seen)
        }
        Kind::TypedArray(label, items) => {
            inspect_array_like(realm, Some(&label), &items, depth, seen)
        }
        Kind::Promise(state, value) => inspect_promise(realm, state, &value, depth, seen),
        Kind::Other => inspect_ordinary_object(realm, object, depth, seen),
    }
}

fn inspect_error(realm: &mut Realm, object: &ObjRef, depth: usize) -> JsResult<String> {
    let value = JsValue::Object(object.clone());
    let name = crate::vm::get_value_property(realm, &value, &PropKey::from("name"))
        .ok()
        .and_then(|value| value.as_string().map(|text| text.to_string()))
        .unwrap_or_else(|| "Error".to_string());
    let message = crate::vm::get_value_property(realm, &value, &PropKey::from("message"))
        .ok()
        .and_then(|value| value.as_string().map(|text| text.to_string()))
        .unwrap_or_default();
    let mut out = format!("{name}: {message}");
    if let Ok(stack) = crate::vm::get_value_property(realm, &value, &PropKey::from("stack"))
        && let JsValue::String(stack) = stack
    {
        for line in stack.lines() {
            out.push('\n');
            push_indentation(&mut out, depth + 1);
            out.push_str(line);
        }
    }
    Ok(out)
}

fn inspect_promise(
    realm: &mut Realm,
    state: PromiseState,
    value: &JsValue,
    depth: usize,
    seen: &mut HashSet<usize>,
) -> JsResult<String> {
    let mut out = String::from("Promise {");
    let pending = matches!(state, PromiseState::Pending);
    let apply_indentation = depth < 2 && !pending;
    let separator = |out: &mut String| {
        if apply_indentation {
            out.push('\n');
        } else {
            out.push(' ');
        }
    };
    separator(&mut out);
    if apply_indentation {
        push_indentation(&mut out, depth + 1);
    }
    match state {
        PromiseState::Pending => out.push_str("<pending>"),
        PromiseState::Fulfilled => {
            out.push_str(&inspect_raw(realm, value, depth + 1, seen, true)?)
        }
        PromiseState::Rejected => {
            out.push_str("<rejected> ");
            out.push_str(&inspect_raw(realm, value, depth + 1, seen, true)?);
        }
    }
    separator(&mut out);
    if apply_indentation {
        push_indentation(&mut out, depth);
    }
    out.push('}');
    Ok(out)
}

fn inspect_array_like(
    realm: &mut Realm,
    label: Option<&str>,
    items: &[JsValue],
    depth: usize,
    seen: &mut HashSet<usize>,
) -> JsResult<String> {
    if depth >= MAX_EXPANSION_DEPTH {
        return Ok("[Array]".into());
    }
    let mut out = String::new();
    if let Some(label) = label {
        out.push_str(label);
        out.push(' ');
    }
    out.push('[');
    let mut first = false;
    let length = items.len();
    for (index, item) in items.iter().enumerate() {
        if first {
            out.push_str(", ");
        } else {
            out.push(' ');
        }
        out.push_str(&inspect_raw(realm, item, depth + 1, seen, true)?);
        first = true;
        if index >= 99 {
            out.push_str("... ");
            out.push_str(&format!("{}", length - index));
            out.push_str(" more items");
            break;
        }
    }
    if first {
        out.push(' ');
    }
    out.push(']');
    Ok(out)
}

fn inspect_ordinary_object(
    realm: &mut Realm,
    object: &ObjRef,
    depth: usize,
    seen: &mut HashSet<usize>,
) -> JsResult<String> {
    let class_name = instance_class_name(realm, object);
    if depth >= MAX_EXPANSION_DEPTH {
        return Ok("[Object]".into());
    }
    let mut out = String::new();
    if let Some(class_name) = &class_name {
        out.push_str(class_name);
        out.push(' ');
    }
    let keys = crate::vm::proxy::enumerable_own_keys_value(
        realm,
        &JsValue::Object(object.clone()),
    )?;
    let mut indexed: Vec<(u64, String)> = Vec::new();
    let mut rest: Vec<String> = Vec::new();
    for key in keys {
        let key = match key {
            PropKey::Str(text) => text.to_string(),
            PropKey::Index(index) => index.to_string(),
            PropKey::Symbol(_) => continue,
        };
        match array_index_key(&key) {
            Some(index) => indexed.push((index, key)),
            None => rest.push(key),
        }
    }
    indexed.sort_by_key(|(index, _)| *index);
    let ordered = indexed.into_iter().map(|(_, key)| key).chain(rest);

    let apply_indentation = depth < 2;
    let mut first = false;
    out.push('{');
    let mut count = 0usize;
    let values_object = JsValue::Object(object.clone());
    for key in ordered {
        let value = crate::vm::get_value_property(
            realm,
            &values_object,
            &PropKey::from(key.as_str()),
        )?;
        if first {
            out.push(',');
        }
        if apply_indentation {
            out.push('\n');
            push_indentation(&mut out, depth + 1);
        } else {
            out.push(' ');
        }
        if key.parse::<f64>().is_ok() {
            out.push('\'');
            out.push_str(&key);
            out.push('\'');
        } else {
            out.push_str(&key);
        }
        out.push_str(": ");
        out.push_str(&inspect_raw(realm, &value, depth + 1, seen, true)?);
        first = true;
        count += 1;
        if count > 100 {
            out.push_str("... ");
            out.push_str(&format!("{}", count));
            out.push_str(" more items");
            break;
        }
    }
    if first {
        if apply_indentation {
            out.push('\n');
            push_indentation(&mut out, depth);
        } else {
            out.push(' ');
        }
    }
    out.push('}');
    Ok(out)
}

fn array_index_key(key: &str) -> Option<u64> {
    if key.is_empty() || key.len() > 10 {
        return None;
    }
    if key != "0" && key.starts_with('0') {
        return None;
    }
    if !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let value: u64 = key.parse().ok()?;
    (value <= 4_294_967_294).then_some(value)
}

fn instance_class_name(_realm: &mut Realm, object: &ObjRef) -> Option<String> {
    let prototype = object.borrow().prototype.clone()?;
    let constructor = prototype
        .borrow()
        .get_own_value(&PropKey::from("constructor"))?;
    let JsValue::Object(constructor) = constructor else {
        return None;
    };
    let name = constructor
        .borrow()
        .get_own_value(&PropKey::from("name"))
        .and_then(|value| value.as_string().map(|text| text.to_string()))
        .or_else(|| {
            let data = constructor.borrow();
            match &data.kind {
                ObjectKind::Function(function) => Some(function.name.to_string()),
                _ => None,
            }
        })?;
    if name.is_empty() || name == "<anonymous>" || name == "Object" {
        None
    } else {
        Some(name)
    }
}

fn push_indentation(out: &mut String, depth: usize) {
    out.push_str(INDENTATION_LOOKUP.get(depth).copied().unwrap_or(""));
}

fn escape_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch => out.push(ch),
        }
    }
    out
}
