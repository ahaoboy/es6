use crate::object::{ObjRef, ObjectKind};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;
use crate::modules::shared::text;

pub(crate) fn constructor(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let label = match arguments.first() {
        None | Some(JsValue::Undefined) => "utf-8".to_string(),
        Some(value) => crate::vm::to_string(realm, value.clone())?,
    };
    let normalized = text::normalize_encoding(&label).ok_or_else(|| {
        realm.range_error(format!("The \"{label}\" encoding is not supported"))
    })?;
    let mut fatal = false;
    let mut ignore_bom = false;
    if let Some(JsValue::Object(options)) = arguments.get(1) {
        let options_value = JsValue::Object(options.clone());
        if let Some(value) =
            optional_property(realm, &options_value, "fatal")?
        {
            fatal = crate::vm::to_boolean(&value);
        }
        if let Some(value) =
            optional_property(realm, &options_value, "ignoreBOM")?
        {
            ignore_bom = crate::vm::to_boolean(&value);
        }
    }
    let object = match shared::hidden_object(this) {
        Some(object) if !object.borrow().is_function() => object,
        _ => realm.object(),
    };
    if let Some(prototype) = shared::get_property(
        realm,
        &realm.global_get("TextDecoder"),
        "prototype",
    )?
    .as_object()
    {
        object
            .borrow_mut()
            .set_proto(Some(prototype.to_ref()));
    }
    shared::set_hidden(&object, "encoding", JsValue::string(normalized));
    shared::set_hidden(&object, "fatal", JsValue::Bool(fatal));
    shared::set_hidden(&object, "ignoreBOM", JsValue::Bool(ignore_bom));
    shared::set_hidden(&object, "bomSeen", JsValue::Bool(false));
    shared::set_hidden(&object, "pending", JsValue::Object(realm.array(Vec::new())));
    Ok(JsValue::Object(object))
}

fn optional_property(
    realm: &mut Realm,
    object: &JsValue,
    name: &str,
) -> JsResult<Option<JsValue>> {
    let key = crate::object::PropKey::from(name);
    let value = crate::vm::get_value_property(realm, object, &key)?;
    if value.is_undefined() {
        Ok(None)
    } else {
        Ok(Some(value))
    }
}

fn this_object(realm: &Realm, this: &JsValue) -> JsResult<ObjRef> {
    shared::require_this(realm, this, "TextDecoder")
}

fn get_encoding(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    Ok(shared::get_hidden(&object, "encoding").unwrap_or_else(|| JsValue::string("utf-8")))
}

fn get_fatal(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    Ok(JsValue::Bool(shared::get_hidden_bool(&object, "fatal")))
}

fn get_ignore_bom(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    Ok(JsValue::Bool(shared::get_hidden_bool(&object, "ignoreBOM")))
}

fn decode_bytes(realm: &mut Realm, value: &JsValue) -> JsResult<Vec<u8>> {
    match value {
        JsValue::Undefined | JsValue::Null => Ok(Vec::new()),
        JsValue::Object(object) => {
            let kind = {
                let data = object.borrow();
                match &data.kind {
                    ObjectKind::TypedArray(array) => Some((
                        array.bytes.clone(),
                        array.byte_offset,
                        array.byte_length(),
                    )),
                    ObjectKind::DataView(view) => Some((
                        view.bytes.clone(),
                        view.byte_offset,
                        view.byte_length,
                    )),
                    ObjectKind::ArrayBuffer(buffer) => {
                        if buffer.detached {
                            return Ok(Vec::new());
                        }
                        return Ok(buffer.bytes.borrow().clone());
                    }
                    _ => None,
                }
            };
            if let Some((bytes, start, length)) = kind {
                let bytes = bytes.borrow();
                let end = start + length;
                return Ok(if end <= bytes.len() {
                    bytes[start..end].to_vec()
                } else {
                    Vec::new()
                });
            }
            Err(realm.type_error(
                "The input argument must be an ArrayBuffer or ArrayBufferView",
            ))
        }
        _ => Err(realm.type_error(
            "The input argument must be an ArrayBuffer or ArrayBufferView",
        )),
    }
}

fn pending_bytes(object: &ObjRef) -> Vec<u8> {
    match shared::get_hidden(object, "pending") {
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

fn set_pending(realm: &mut Realm, object: &ObjRef, bytes: &[u8]) {
    let values = bytes
        .iter()
        .map(|byte| JsValue::Int(*byte as i32))
        .collect();
    let array = realm.array(values);
    shared::set_hidden(object, "pending", JsValue::Object(array));
}

fn utf8_incomplete_tail(bytes: &[u8]) -> usize {
    let len = bytes.len();
    for i in 1..=4.min(len) {
        let byte = bytes[len - i];
        if byte < 0x80 {
            return 0;
        }
        if byte >= 0xC0 {
            let expected = match byte {
                0xC2..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF4 => 4,
                _ => return 0,
            };
            if i >= expected {
                return 0;
            }
            let tail = &bytes[len - i + 1..];
            for (j, &c) in tail.iter().enumerate() {
                if j == 0 {
                    let valid = match byte {
                        0xE0 => (0xA0..=0xBF).contains(&c),
                        0xED => (0x80..=0x9F).contains(&c),
                        0xF0 => (0x90..=0xBF).contains(&c),
                        0xF4 => (0x80..=0x8F).contains(&c),
                        _ => (0x80..=0xBF).contains(&c),
                    };
                    if !valid {
                        return 0;
                    }
                } else if c & 0xC0 != 0x80 {
                    return 0;
                }
            }
            return i;
        }
    }
    0
}

fn decode(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let input = decode_bytes(realm, &crate::builtins::arg(arguments, 0))?;
    let mut stream = false;
    if let Some(JsValue::Object(options)) = arguments.get(1) {
        let options_value = JsValue::Object(options.clone());
        if let Some(value) = optional_property(realm, &options_value, "stream")? {
            stream = crate::vm::to_boolean(&value);
        }
    }
    let encoding = shared::get_hidden_string(&object, "encoding")
        .unwrap_or_else(|| "utf-8".to_string());
    let fatal = shared::get_hidden_bool(&object, "fatal");
    let ignore_bom = shared::get_hidden_bool(&object, "ignoreBOM");
    let mut bom_seen = shared::get_hidden_bool(&object, "bomSeen");
    let mut data = pending_bytes(&object);
    set_pending(realm, &object, &[]);
    data.extend_from_slice(&input);

    let mut decode_start = 0usize;
    if !ignore_bom && !bom_seen {
        let skip = match encoding.as_str() {
            "utf-8" if data.starts_with(&[0xEF, 0xBB, 0xBF]) => 3,
            "utf-16le" if data.starts_with(&[0xFF, 0xFE]) => 2,
            "utf-16be" if data.starts_with(&[0xFE, 0xFF]) => 2,
            _ => 0,
        };
        if skip > 0 {
            bom_seen = true;
            decode_start = skip;
        } else if stream
            && match encoding.as_str() {
                "utf-8" => data == [0xEF] || data == [0xEF, 0xBB],
                "utf-16le" => data == [0xFF],
                "utf-16be" => data == [0xFE],
                _ => false,
            }
        {
            set_pending(realm, &object, &data);
            shared::set_hidden(&object, "bomSeen", JsValue::Bool(bom_seen));
            return Ok(JsValue::string(""));
        } else if !data.is_empty() {
            bom_seen = true;
        }
    }

    let data = &data[decode_start..];
    let mut decode_end = data.len();
    if stream {
        match encoding.as_str() {
            "utf-8" => {
                decode_end = decode_end.saturating_sub(utf8_incomplete_tail(data));
            }
            "utf-16le" | "utf-16be" => {
                if decode_end % 2 == 1 {
                    decode_end -= 1;
                }
                if decode_end >= 2 {
                    let last = if encoding == "utf-16le" {
                        u16::from_le_bytes([data[decode_end - 2], data[decode_end - 1]])
                    } else {
                        u16::from_be_bytes([data[decode_end - 2], data[decode_end - 1]])
                    };
                    if (0xD800..=0xDBFF).contains(&last) {
                        decode_end -= 2;
                    }
                }
            }
            _ => {}
        }
        if decode_end < data.len() {
            set_pending(realm, &object, &data[decode_end..]);
        }
        shared::set_hidden(&object, "bomSeen", JsValue::Bool(bom_seen));
    }

    let result = match text::decode_bytes(&data[..decode_end], &encoding, fatal) {
        Ok(result) => result,
        Err(message) => {
            set_pending(realm, &object, &[]);
            shared::set_hidden(&object, "bomSeen", JsValue::Bool(false));
            return Err(realm.type_error(message));
        }
    };
    if !stream {
        shared::set_hidden(&object, "bomSeen", JsValue::Bool(false));
        set_pending(realm, &object, &[]);
    }
    Ok(JsValue::string(result))
}

pub(crate) fn install(realm: &mut Realm, _constructor: ObjRef, prototype: ObjRef) {
    shared::define_getter(realm, &prototype, "encoding", get_encoding);
    shared::define_getter(realm, &prototype, "fatal", get_fatal);
    shared::define_getter(realm, &prototype, "ignoreBOM", get_ignore_bom);
    shared::define_to_string_tag(realm, &prototype, "TextDecoder");
    shared::set_method(realm, &prototype, "decode", 2, decode);
}
