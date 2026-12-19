//! Common helpers shared by the host modules.
#![allow(dead_code)]

pub(crate) mod format;
pub(crate) mod text;

use crate::builtins::{arg, define_method};
use crate::object::{
    ObjRef, Object, ObjectKind, PropKey, Property, TypedArrayData, TypedArrayKind,
};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

const HIDDEN_PREFIX: &str = "\0llrt_";

pub(crate) fn hidden_key(name: &str) -> String {
    format!("{HIDDEN_PREFIX}{name}")
}

pub(crate) fn set_hidden(object: &ObjRef, name: &str, value: impl Into<JsValue>) {
    object
        .borrow_mut()
        .define(hidden_key(name), Property::hidden(value.into()));
}

pub(crate) fn get_hidden(object: &ObjRef, name: &str) -> Option<JsValue> {
    object
        .borrow()
        .get_own_value(&PropKey::from(hidden_key(name)))
}

pub(crate) fn get_hidden_string(object: &ObjRef, name: &str) -> Option<String> {
    get_hidden(object, name).and_then(|value| value.as_string().map(|text| text.to_string()))
}

pub(crate) fn get_hidden_bool(object: &ObjRef, name: &str) -> bool {
    get_hidden(object, name).is_some_and(|value| crate::vm::to_boolean(&value))
}

pub(crate) fn get_hidden_number(object: &ObjRef, name: &str) -> Option<f64> {
    get_hidden(object, name).and_then(|value| value.as_number())
}

pub(crate) fn hidden_object(value: &JsValue) -> Option<ObjRef> {
    match value {
        JsValue::Object(object) => Some(object.clone()),
        _ => None,
    }
}

pub(crate) fn require_this(
    realm: &Realm,
    this: &JsValue,
    class_name: &str,
) -> JsResult<ObjRef> {
    if let JsValue::Object(object) = this
        && !object.borrow().is_function()
    {
        return Ok(object.clone());
    }
    Err(realm.type_error(format!("{class_name} method called on incompatible receiver")))
}

/// Construct helper for native classes. Returns the prototype object.
pub(crate) fn make_class(
    realm: &mut Realm,
    name: &str,
    length: u32,
    constructor: impl Fn(&mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'static,
) -> (JsValue, ObjRef) {
    let prototype = realm.object();
    let function = realm.native_function(name, length, constructor);
    if let JsValue::Object(object) = &function {
        object
            .borrow_mut()
            .define("prototype", Property::hidden(JsValue::Object(prototype.clone())));
    }
    prototype
        .borrow_mut()
        .define("constructor", Property::hidden(function.clone()));
    (function, prototype)
}

pub(crate) fn install_global_class(
    realm: &mut Realm,
    name: &str,
    length: u32,
    constructor: impl Fn(&mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'static,
) -> (ObjRef, ObjRef) {
    let (function, prototype) = make_class(realm, name, length, constructor);
    let function_object = function
        .as_object()
        .expect("native function is an object")
        .to_ref();
    Object::from_ref(realm.global.clone()).set(name, function);
    (function_object, prototype)
}

pub(crate) fn define_getter(
    realm: &mut Realm,
    target: &ObjRef,
    name: &str,
    getter: impl Fn(&mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'static,
) {
    crate::builtins::define_accessor(realm, target, name, getter, None);
}

pub(crate) fn define_accessor(
    realm: &mut Realm,
    target: &ObjRef,
    name: &str,
    getter: impl Fn(&mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'static,
    setter: Option<crate::object::NativeFn>,
) {
    crate::builtins::define_accessor(realm, target, name, getter, setter);
}

pub(crate) fn define_to_string_tag(realm: &mut Realm, target: &ObjRef, tag: &str) {
    let symbol = realm.well_known_symbol("toStringTag");
    target.borrow_mut().define(
        PropKey::Symbol(symbol),
        Property::new(
            JsValue::string(tag),
            None,
            None,
            false,
            false,
            true,
        ),
    );
}

pub(crate) fn set_method(
    realm: &mut Realm,
    target: &ObjRef,
    name: &str,
    length: u32,
    function: impl Fn(&mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'static,
) {
    define_method(realm, target, name, length, function);
}

pub(crate) fn set_method_symbol(
    realm: &mut Realm,
    target: &ObjRef,
    symbol: u32,
    name: &str,
    length: u32,
    function: impl Fn(&mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'static,
) {
    crate::builtins::define_method_symbol(realm, target, symbol, name, length, function);
}

pub(crate) fn set_property(target: &ObjRef, name: &str, value: impl Into<JsValue>) {
    target
        .borrow_mut()
        .define(name, Property::data(value.into()));
}

pub(crate) fn get_property(realm: &mut Realm, value: &JsValue, name: &str) -> JsResult<JsValue> {
    crate::vm::get_value_property(realm, value, &PropKey::from(name))
}

pub(crate) fn set_property_value(
    realm: &mut Realm,
    target: &JsValue,
    name: &str,
    value: JsValue,
) -> JsResult<()> {
    crate::vm::set_value_property(realm, target, &PropKey::from(name), value, true)
}

pub(crate) fn string_argument(
    realm: &mut Realm,
    arguments: &[JsValue],
    index: usize,
) -> JsResult<String> {
    crate::vm::to_string(realm, arg(arguments, index))
}

pub(crate) fn bytes_from_value(realm: &mut Realm, value: JsValue) -> JsResult<Vec<u8>> {
    match value {
        JsValue::String(text) => Ok(text.as_bytes().to_vec()),
        JsValue::Object(object) => {
            let (typed, view, buffer, array, other) = {
                let data = object.borrow();
                match &data.kind {
                    ObjectKind::TypedArray(array) => (
                        Some((
                            array.bytes.clone(),
                            array.byte_offset,
                            array.byte_length(),
                        )),
                        None,
                        None,
                        None,
                        false,
                    ),
                    ObjectKind::DataView(view) => (
                        None,
                        Some((view.bytes.clone(), view.byte_offset, view.byte_length)),
                        None,
                        None,
                        false,
                    ),
                    ObjectKind::ArrayBuffer(buffer) => (
                        None,
                        None,
                        Some((buffer.bytes.clone(), buffer.detached)),
                        None,
                        false,
                    ),
                    ObjectKind::Array(array) => (
                        None,
                        None,
                        None,
                        Some(array.items.clone()),
                        false,
                    ),
                    _ => (None, None, None, None, true),
                }
            };
            if other {
                let text = crate::vm::to_string(realm, JsValue::Object(object))?;
                return Ok(text.into_bytes());
            }
            if let Some((bytes, start, length)) = typed {
                let bytes = bytes.borrow();
                let end = start + length;
                return Ok(if end <= bytes.len() {
                    bytes[start..end].to_vec()
                } else {
                    Vec::new()
                });
            }
            if let Some((bytes, start, length)) = view {
                let bytes = bytes.borrow();
                let end = start + length;
                return Ok(if end <= bytes.len() {
                    bytes[start..end].to_vec()
                } else {
                    Vec::new()
                });
            }
            if let Some((bytes, detached)) = buffer {
                return Ok(if detached {
                    Vec::new()
                } else {
                    bytes.borrow().clone()
                });
            }
            if let Some(items) = array {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    if let Some(item) = item {
                        let number = crate::vm::to_number(realm, item)?;
                        out.push(crate::vm::to_uint32(number) as u8);
                    } else {
                        out.push(0);
                    }
                }
                return Ok(out);
            }
            Ok(Vec::new())
        }
        other => Ok(crate::vm::to_string(realm, other)?.into_bytes()),
    }
}

pub(crate) fn byte_array_value(realm: &mut Realm, bytes: Vec<u8>) -> JsValue {
    let length = bytes.len();
    let buffer = realm.array_buffer_from(bytes);
    let bytes = match &buffer.borrow().kind {
        ObjectKind::ArrayBuffer(data) => data.bytes.clone(),
        _ => unreachable!(),
    };
    let array = realm.typed_array(TypedArrayData {
        kind: TypedArrayKind::Uint8,
        buffer,
        bytes,
        byte_offset: 0,
        length,
    });
    JsValue::Object(array)
}

pub(crate) fn buffer_value(realm: &mut Realm, bytes: Vec<u8>) -> JsValue {
    #[cfg(feature = "buffer")]
    {
        crate::modules::buffer::from_bytes(realm, bytes)
    }
    #[cfg(not(feature = "buffer"))]
    {
        byte_array_value(realm, bytes)
    }
}

pub(crate) fn event_key(event: &str) -> String {
    format!("ev:{event}")
}

pub(crate) fn listeners_for(target: &ObjRef, event: &str) -> Vec<JsValue> {
    match get_hidden(target, &event_key(event)) {
        Some(JsValue::Object(array)) => array.borrow().array_items().unwrap_or_default(),
        _ => Vec::new(),
    }
}

pub(crate) fn add_listener(
    realm: &mut Realm,
    target: &ObjRef,
    event: &str,
    callback: JsValue,
) -> JsResult<()> {
    if !callback.is_function() {
        return Err(realm.type_error("listener must be a function"));
    }
    let mut listeners = listeners_for(target, event);
    listeners.push(callback);
    let array = realm.array(listeners);
    set_hidden(target, &event_key(event), JsValue::Object(array));
    Ok(())
}

pub(crate) fn emit_event(
    realm: &mut Realm,
    target: &ObjRef,
    event: &str,
    arguments: &[JsValue],
) -> JsResult<bool> {
    let listeners = listeners_for(target, event);
    if listeners.is_empty() {
        return Ok(false);
    }
    let this = JsValue::Object(target.clone());
    for listener in listeners {
        crate::vm::call_value(realm, listener, this.clone(), arguments)?;
    }
    Ok(true)
}

pub(crate) fn remove_event_listener(
    realm: &mut Realm,
    target: &ObjRef,
    event: &str,
    callback: &JsValue,
) -> JsResult<bool> {
    let listeners = listeners_for(target, event);
    let before = listeners.len();
    let remaining: Vec<JsValue> = listeners
        .into_iter()
        .filter(|listener| !crate::vm::strict_equals(listener, callback))
        .collect();
    if remaining.len() == before {
        return Ok(false);
    }
    let array = realm.array(remaining);
    set_hidden(target, &event_key(event), JsValue::Object(array));
    Ok(true)
}


