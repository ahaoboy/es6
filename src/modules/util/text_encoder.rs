use crate::object::{ObjRef, ObjectKind};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;

pub(crate) fn constructor(
    realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = realm.object();
    if let Some(prototype) = shared::get_property(
        realm,
        &realm.global_get("TextEncoder"),
        "prototype",
    )?
    .as_object()
    {
        object
            .borrow_mut()
            .set_proto(Some(prototype.to_ref()));
    }
    Ok(JsValue::Object(object))
}

fn encoding(
    _realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    Ok(JsValue::string("utf-8"))
}

fn encode(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    match arguments.first() {
        None | Some(JsValue::Undefined) => Ok(shared::byte_array_value(realm, Vec::new())),
        Some(JsValue::String(text)) => {
            Ok(shared::byte_array_value(realm, text.as_bytes().to_vec()))
        }
        Some(_) => Err(realm.type_error("The \"string\" argument must be a string.")),
    }
}

fn encode_into(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let source = crate::builtins::arg(arguments, 0);
    let JsValue::String(source) = source else {
        return Err(realm.type_error("src must be a string"));
    };
    let destination = crate::builtins::arg(arguments, 1);
    let JsValue::Object(destination) = destination else {
        return Err(realm.type_error(
            "The \"dest\" argument must be an instance of Uint8Array.",
        ));
    };
    let (bytes, offset, length) = {
        let data = destination.borrow();
        match &data.kind {
            ObjectKind::TypedArray(array)
                if array.kind == crate::object::TypedArrayKind::Uint8 =>
            {
                (array.bytes.clone(), array.byte_offset, array.length)
            }
            _ => {
                return Err(realm.type_error(
                    "The \"dest\" argument must be an instance of Uint8Array.",
                ));
            }
        }
    };
    let mut written = 0usize;
    let mut read = 0usize;
    let mut encoded = Vec::new();
    for ch in source.as_str().chars() {
        let mut buffer = [0u8; 4];
        let text = ch.encode_utf8(&mut buffer);
        if written + text.len() > length {
            break;
        }
        encoded.extend_from_slice(text.as_bytes());
        written += text.len();
        read += ch.len_utf16();
    }
    if written > 0 {
        let mut target = bytes.borrow_mut();
        if offset + written <= target.len() {
            target[offset..offset + written].copy_from_slice(&encoded);
        }
    }
    let result = realm.object();
    shared::set_property(&result, "read", JsValue::number(read as f64));
    shared::set_property(&result, "written", JsValue::number(written as f64));
    Ok(JsValue::Object(result))
}

pub(crate) fn install(realm: &mut Realm, constructor: ObjRef, prototype: ObjRef) {
    let _ = constructor;
    shared::define_getter(realm, &prototype, "encoding", encoding);
    shared::define_to_string_tag(realm, &prototype, "TextEncoder");
    shared::set_method(realm, &prototype, "encode", 1, encode);
    shared::set_method(realm, &prototype, "encodeInto", 2, encode_into);
}
