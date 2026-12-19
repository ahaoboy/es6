//! `assert` module, following LLRT's `llrt_assert`.

use crate::object::Property;
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let assert = realm.native_function("ok", 2, ok);
    if let JsValue::Object(object) = &assert {
        object
            .borrow_mut()
            .define("ok", Property::data(assert.clone()));
        object
            .borrow_mut()
            .define("default", Property::data(assert.clone()));
    }
    assert
}

fn default_error(realm: &Realm) -> JsValue {
    realm.error_object(
        "Error",
        "AssertionError: The expression was evaluated to a falsy value",
    )
}

fn ok(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = crate::builtins::arg(arguments, 0);
    let truthy = match &value {
        JsValue::Int(value) => *value != 0,
        JsValue::Float(value) => *value != 0.0 && !value.is_nan(),
        JsValue::String(value) => !value.is_empty(),
        JsValue::Bool(value) => *value,
        JsValue::BigInt(value) => !value.is_zero(),
        JsValue::Undefined | JsValue::Null => false,
        JsValue::Symbol(_) | JsValue::Object(_) => true,
    };
    if truthy {
        return Ok(JsValue::Undefined);
    }
    let message = crate::builtins::arg(arguments, 1);
    match message {
        JsValue::String(message) => Err(realm.error_object("Error", message.as_str())),
        JsValue::Object(object) if object.borrow().is_error() => {
            Err(JsValue::Object(object))
        }
        _ => Err(default_error(realm)),
    }
}
