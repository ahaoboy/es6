//! `Blob` and `File` classes exposed by the `buffer` module.

use crate::object::{ObjRef, ObjectKind, PropKey};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;

fn blob_prototype(realm: &Realm) -> Option<ObjRef> {
    let constructor = realm.global_get("Blob");
    let object = constructor.as_object()?;
    match object.get("prototype") {
        JsValue::Object(prototype) => Some(prototype),
        _ => None,
    }
}

fn get_bytes(realm: &mut Realm, this: &JsValue) -> JsResult<Vec<u8>> {
    let object = shared::require_this(realm, this, "Blob")?;
    match shared::get_hidden(&object, "blob_bytes") {
        Some(JsValue::Object(buffer)) => {
            let data = buffer.borrow();
            match &data.kind {
                ObjectKind::ArrayBuffer(buffer) => Ok(buffer.bytes.borrow().clone()),
                _ => Ok(Vec::new()),
            }
        }
        _ => Ok(Vec::new()),
    }
}

fn blob_bytes(realm: &mut Realm, this: &JsValue) -> JsResult<Vec<u8>> {
    get_bytes(realm, this)
}

pub(crate) fn create_blob(realm: &mut Realm, bytes: Vec<u8>, content_type: &str) -> ObjRef {
    let object = realm.object();
    if let Some(prototype) = blob_prototype(realm) {
        object.borrow_mut().set_proto(Some(prototype));
    }
    let buffer = realm.array_buffer_from(bytes);
    shared::set_hidden(&object, "blob_bytes", JsValue::Object(buffer));
    shared::set_hidden(&object, "blob_type", JsValue::string(content_type));
    shared::set_hidden(&object, "blob_file", JsValue::Bool(false));
    object
}

fn is_blob(realm: &Realm, value: &JsValue) -> Option<ObjRef> {
    let JsValue::Object(object) = value else {
        return None;
    };
    if shared::get_hidden(object, "blob_bytes").is_some() {
        return Some(object.clone());
    }
    if let Some(prototype) = blob_prototype(realm) {
        let mut current = object.borrow().prototype.clone();
        while let Some(candidate) = current {
            if crate::gc::Gc::ptr_eq(&candidate, &prototype) {
                return Some(object.clone());
            }
            current = candidate.borrow().prototype.clone();
        }
    }
    None
}

fn init_blob(
    realm: &mut Realm,
    object: &ObjRef,
    data: Option<&JsValue>,
    options: Option<&JsValue>,
) -> JsResult<()> {
    let mut endings_native = false;
    let mut content_type = String::new();
    if let Some(JsValue::Object(options)) = options {
        let options_value = JsValue::Object(options.clone());
        let endings =
            crate::vm::get_value_property(realm, &options_value, &PropKey::from("endings"))?;
        if let JsValue::String(text) = endings {
            endings_native = text.as_str() == "native";
        }
        let kind =
            crate::vm::get_value_property(realm, &options_value, &PropKey::from("type"))?;
        if !kind.is_undefined() {
            let text = crate::vm::to_string(realm, kind)?;
            content_type = text.trim().to_ascii_lowercase();
        }
    }
    let mut bytes = Vec::new();
    if let Some(data) = data
        && !data.is_undefined()
        && !data.is_null()
    {
        let parts = crate::vm::iterable_items(realm, data.clone())?;
        for part in parts {
            if let Some(blob) = is_blob(realm, &part) {
                let blob_value = JsValue::Object(blob);
                bytes.extend(blob_bytes(realm, &blob_value)?);
                continue;
            }
            match &part {
                JsValue::String(text) => {
                    let mut text = text.to_string();
                    if endings_native && !cfg!(windows) {
                        text = text.replace("\r\n", "\n").replace('\r', "\n");
                    }
                    bytes.extend_from_slice(text.as_bytes());
                }
                JsValue::Object(object) => {
                    let is_view = {
                        let data = object.borrow();
                        matches!(
                            data.kind,
                            ObjectKind::ArrayBuffer(_)
                                | ObjectKind::TypedArray(_)
                                | ObjectKind::DataView(_)
                        )
                    };
                    if is_view {
                        bytes.extend(shared::bytes_from_value(realm, part)?);
                    } else {
                        let text = crate::vm::to_string(realm, part)?;
                        bytes.extend_from_slice(text.as_bytes());
                    }
                }
                other => {
                    let text = crate::vm::to_string(realm, other.clone())?;
                    bytes.extend_from_slice(text.as_bytes());
                }
            }
        }
    }
    let buffer = realm.array_buffer_from(bytes);
    shared::set_hidden(object, "blob_bytes", JsValue::Object(buffer));
    shared::set_hidden(object, "blob_type", JsValue::string(content_type));
    shared::set_hidden(object, "blob_file", JsValue::Bool(false));
    Ok(())
}

fn constructor(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let existing = match shared::hidden_object(this) {
        Some(object) if !object.borrow().is_function() => Some(object),
        _ => None,
    };
    let object = match existing {
        Some(object) => object,
        None => {
            let object = realm.object();
            if let Some(prototype) = blob_prototype(realm) {
                object.borrow_mut().set_proto(Some(prototype));
            }
            object
        }
    };
    init_blob(
        realm,
        &object,
        arguments.first(),
        arguments.get(1),
    )?;
    Ok(JsValue::Object(object))
}

fn get_size(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let bytes = get_bytes(realm, this)?;
    Ok(JsValue::number(bytes.len() as f64))
}

fn get_type(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "Blob")?;
    Ok(shared::get_hidden(&object, "blob_type").unwrap_or_else(|| JsValue::string("")))
}

fn resolved_promise(realm: &mut Realm, value: JsValue) -> JsResult<JsValue> {
    let promise = realm.promise();
    crate::promise::resolve(realm, &promise, value)?;
    Ok(JsValue::Object(promise))
}

fn text(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let bytes = get_bytes(realm, this)?;
    let string = String::from_utf8_lossy(&bytes).into_owned();
    resolved_promise(realm, JsValue::string(string))
}

fn array_buffer(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let bytes = get_bytes(realm, this)?;
    let buffer = realm.array_buffer_from(bytes);
    resolved_promise(realm, JsValue::Object(buffer))
}

fn bytes_method(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let bytes = get_bytes(realm, this)?;
    let array = shared::byte_array_value(realm, bytes);
    resolved_promise(realm, array)
}

fn slice(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let bytes = get_bytes(realm, this)?;
    let length = bytes.len();
    let start_value = crate::builtins::arg(arguments, 0);
    let start = if start_value.is_undefined() {
        0
    } else {
        crate::builtins::normalize_index(
            crate::vm::to_number(realm, start_value)?,
            length,
        )
    };
    let end_value = crate::builtins::arg(arguments, 1);
    let end = if end_value.is_undefined() {
        length
    } else {
        crate::builtins::normalize_index(crate::vm::to_number(realm, end_value)?, length)
    };
    let end = end.max(start);
    let content_type = match arguments.get(2) {
        Some(value) if !value.is_undefined() && !value.is_null() => {
            crate::vm::to_string(realm, value.clone())?
                .trim()
                .to_ascii_lowercase()
        }
        _ => String::new(),
    };
    let blob = create_blob(realm, bytes[start..end].to_vec(), &content_type);
    Ok(JsValue::Object(blob))
}

fn text_stream(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let bytes = get_bytes(realm, this)?;
    let text_value = String::from_utf8_lossy(&bytes).into_owned();
    let stream = realm.object();
    shared::set_hidden(&stream, "blob_stream_text", JsValue::string(text_value));
    shared::set_hidden(&stream, "blob_stream_consumed", JsValue::Bool(false));
    shared::set_method(realm, &stream, "getReader", 0, |realm, this, _| {
        let stream = shared::require_this(realm, this, "ReadableStream")?;
        let reader = realm.object();
        shared::set_hidden(&reader, "blob_stream", JsValue::Object(stream));
        shared::set_method(realm, &reader, "read", 0, reader_read);
        shared::set_method(realm, &reader, "releaseLock", 0, |_, _, _| Ok(JsValue::Undefined));
        Ok(JsValue::Object(reader))
    });
    Ok(JsValue::Object(stream))
}

fn reader_read(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let reader = shared::require_this(realm, this, "ReadableStreamDefaultReader")?;
    let Some(JsValue::Object(stream)) = shared::get_hidden(&reader, "blob_stream") else {
        return resolved_promise(
            realm,
            {
                let object = realm.object();
                shared::set_property(&object, "value", JsValue::Undefined);
                shared::set_property(&object, "done", JsValue::Bool(true));
                JsValue::Object(object)
            },
        );
    };
    let consumed = shared::get_hidden_bool(&stream, "blob_stream_consumed");
    let text = shared::get_hidden_string(&stream, "blob_stream_text").unwrap_or_default();
    let (value, done) = if consumed || text.is_empty() {
        (JsValue::Undefined, true)
    } else {
        shared::set_hidden(&stream, "blob_stream_consumed", JsValue::Bool(true));
        (JsValue::string(text), false)
    };
    let result = realm.object();
    shared::set_property(&result, "value", value);
    shared::set_property(&result, "done", JsValue::Bool(done));
    resolved_promise(realm, JsValue::Object(result))
}

fn stream_method(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    text_stream(realm, this, arguments)
}

fn file_constructor(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let existing = match shared::hidden_object(this) {
        Some(object) if !object.borrow().is_function() => Some(object),
        _ => None,
    };
    let object = match existing {
        Some(object) => object,
        None => {
            let object = realm.object();
            let prototype = realm
                .global_get("File")
                .as_object()
                .and_then(|constructor| constructor.get("prototype").as_object())
                .map(|prototype| prototype.to_ref());
            if let Some(prototype) = prototype {
                object.borrow_mut().set_proto(Some(prototype));
            }
            object
        }
    };
    init_blob(
        realm,
        &object,
        arguments.first(),
        arguments.get(2),
    )?;
    shared::set_hidden(&object, "blob_file", JsValue::Bool(true));
    let name = match arguments.get(1) {
        Some(value) => crate::vm::to_string(realm, value.clone())?,
        None => String::new(),
    };
    shared::set_hidden(&object, "blob_name", JsValue::string(name));
    let mut last_modified = now_millis();
    if let Some(JsValue::Object(options)) = arguments.get(2) {
        let options_value = JsValue::Object(options.clone());
        let value = crate::vm::get_value_property(
            realm,
            &options_value,
            &PropKey::from("lastModified"),
        )?;
        if !value.is_undefined() {
            let number = crate::vm::to_number(realm, value)?;
            if number.is_finite() {
                last_modified = number;
            }
        }
    }
    shared::set_hidden(
        &object,
        "blob_last_modified",
        JsValue::number(last_modified),
    );
    Ok(JsValue::Object(object))
}

fn now_millis() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as f64)
        .unwrap_or(0.0)
}

fn file_name(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "File")?;
    Ok(shared::get_hidden(&object, "blob_name").unwrap_or_else(|| JsValue::string("")))
}

fn file_last_modified(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "File")?;
    Ok(shared::get_hidden(&object, "blob_last_modified").unwrap_or_else(|| JsValue::number(0.0)))
}

pub(crate) fn install(realm: &mut Realm) {
    let (_, blob_proto) = shared::install_global_class(realm, "Blob", 2, constructor);
    shared::define_getter(realm, &blob_proto, "size", get_size);
    shared::define_getter(realm, &blob_proto, "type", get_type);
    shared::define_to_string_tag(realm, &blob_proto, "Blob");
    shared::set_method(realm, &blob_proto, "text", 0, text);
    shared::set_method(realm, &blob_proto, "arrayBuffer", 0, array_buffer);
    shared::set_method(realm, &blob_proto, "bytes", 0, bytes_method);
    shared::set_method(realm, &blob_proto, "slice", 3, slice);
    shared::set_method(realm, &blob_proto, "textStream", 0, text_stream);
    shared::set_method(realm, &blob_proto, "stream", 0, stream_method);

    let (_, file_proto) = shared::install_global_class(realm, "File", 3, file_constructor);
    file_proto.borrow_mut().set_proto(Some(blob_proto));
    shared::define_getter(realm, &file_proto, "name", file_name);
    shared::define_getter(realm, &file_proto, "lastModified", file_last_modified);
    shared::define_to_string_tag(realm, &file_proto, "File");
}
