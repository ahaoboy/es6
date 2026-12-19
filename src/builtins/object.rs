use crate::gc::{Gc, GcRefCell};
use std::rc::Rc;

use super::*;
use crate::object::{PropKey, Property};
use crate::value::JsValue;

// QuickJS: JS_AddIntrinsicObject / js_object_constructor (quickjs.c).
pub fn install(realm: &mut Realm) {
    let prototype = realm.object_proto.clone();
    install_constructor(realm, "Object", 1, constructor, &prototype);
    define_method(realm, &prototype, "toString", 0, to_string);
    define_method(realm, &prototype, "toLocaleString", 0, to_string);
    define_method(realm, &prototype, "valueOf", 0, value_of);
    define_method(realm, &prototype, "hasOwnProperty", 1, has_own_property);
    define_method(realm, &prototype, "isPrototypeOf", 1, is_prototype_of);
    define_method(
        realm,
        &prototype,
        "propertyIsEnumerable",
        1,
        property_is_enumerable,
    );
    define_accessor(
        realm,
        &prototype,
        "__proto__",
        get_proto,
        Some(Rc::new(set_proto)),
    );

    let constructor = realm.global_get("Object").as_object().unwrap();
    let target = constructor.to_ref();
    define_method(realm, &target, "keys", 1, keys);
    define_method(realm, &target, "values", 1, values);
    define_method(realm, &target, "entries", 1, entries);
    define_method(realm, &target, "assign", 2, assign);
    define_method(realm, &target, "create", 2, create);
    define_method(realm, &target, "getPrototypeOf", 1, get_proto_of);
    define_method(realm, &target, "setPrototypeOf", 2, set_proto_of);
    define_method(realm, &target, "defineProperty", 3, define_property);
    define_method(realm, &target, "defineProperties", 2, define_properties);
    define_method(
        realm,
        &target,
        "getOwnPropertyDescriptor",
        2,
        get_own_property_descriptor,
    );
    define_method(
        realm,
        &target,
        "getOwnPropertyDescriptors",
        1,
        get_own_property_descriptors,
    );
    define_method(
        realm,
        &target,
        "getOwnPropertyNames",
        1,
        get_own_property_names,
    );
    define_method(
        realm,
        &target,
        "getOwnPropertySymbols",
        1,
        get_own_property_symbols,
    );
    define_method(realm, &target, "freeze", 1, freeze);
    define_method(realm, &target, "isFrozen", 1, is_frozen);
    define_method(realm, &target, "seal", 1, seal);
    define_method(realm, &target, "isSealed", 1, is_sealed);
    define_method(realm, &target, "preventExtensions", 1, prevent_extensions);
    define_method(realm, &target, "isExtensible", 1, is_extensible);
    define_method(realm, &target, "is", 2, is);
    define_method(realm, &target, "fromEntries", 1, from_entries);
    define_method(realm, &target, "hasOwn", 2, has_own);
}

fn constructor(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    match arg(arguments, 0) {
        JsValue::Undefined | JsValue::Null => Ok(JsValue::Object(realm.object())),
        JsValue::Object(value) => Ok(JsValue::Object(value)),
        JsValue::String(value) => Ok(JsValue::Object(realm.boxed_string(value))),
        JsValue::Int(_) | JsValue::Float(_) => {
            let value = crate::vm::to_number(realm, arg(arguments, 0))?;
            Ok(JsValue::Object(realm.boxed_number(value)))
        }
        JsValue::Bool(value) => Ok(JsValue::Object(realm.boxed_bool(value))),
        JsValue::BigInt(value) => Ok(JsValue::Object(realm.boxed_bigint(value))),
        JsValue::Symbol(value) => Ok(JsValue::Symbol(value)),
    }
}

fn to_string(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    if this.is_nullish() {
        return Ok(JsValue::string("[object Undefined]"));
    }
    if let JsValue::Object(object) = this {
        let data = object.borrow();
        let name = super::object_kind_name(&data);
        return Ok(JsValue::string(format!("[object {name}]")));
    }
    let _ = realm;
    Ok(JsValue::string(format!(
        "[object {}]",
        match this {
            JsValue::String(_) => "String",
            JsValue::Int(_) | JsValue::Float(_) => "Number",
            JsValue::Bool(_) => "Boolean",
            JsValue::BigInt(_) => "BigInt",
            JsValue::Symbol(_) => "Symbol",
            _ => "Object",
        }
    )))
}

fn value_of(_realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    Ok(this.clone())
}

fn has_own_property(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = require_object(realm, this)?;
    let key = crate::vm::to_property_key(realm, arg(arguments, 0))?;
    let object = JsValue::Object(object.to_ref());
    Ok(JsValue::Bool(crate::vm::proxy::has_own_value(
        realm, &object, &key,
    )?))
}

fn is_prototype_of(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = arg(arguments, 0);
    let Some(prototype) = this.as_object() else {
        return Ok(JsValue::Bool(false));
    };
    if !value.is_object() {
        return Ok(JsValue::Bool(false));
    }
    Ok(JsValue::Bool(crate::vm::proxy::prototype_chain_contains(
        realm,
        value,
        &prototype.to_ref(),
    )?))
}

fn property_is_enumerable(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = require_object(realm, this)?;
    let object = JsValue::Object(object.to_ref());
    let key = crate::vm::to_property_key(realm, arg(arguments, 0))?;
    let descriptor =
        crate::vm::proxy::get_own_property_descriptor_value(realm, &object, &key)?;
    if descriptor.is_undefined() {
        return Ok(JsValue::Bool(false));
    }
    let enumerable = crate::vm::get_value_property(
        realm,
        &descriptor,
        &PropKey::from("enumerable"),
    )?;
    Ok(JsValue::Bool(crate::vm::to_boolean(&enumerable)))
}

fn get_proto(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let _object = require_object(realm, this)?;
    crate::vm::proxy::get_prototype_of_value(realm, this)
}

fn set_proto(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let _object = require_object(realm, this)?;
    let proto = arg(arguments, 0);
    if !proto.is_object() && !proto.is_null() {
        return Err(realm.type_error("Object prototype may only be an Object or null"));
    }
    crate::vm::proxy::set_prototype_of_value(realm, this, proto)?;
    Ok(this.clone())
}

/// `ToObject` (ES2022 7.1.18): primitives box into wrapper objects, so
/// `Object.keys("ab")` works like in every engine.
fn to_object_value(realm: &mut Realm, value: &JsValue) -> JsResult<JsValue> {
    match value {
        JsValue::Object(_) => Ok(value.clone()),
        JsValue::String(text) => {
            let object = realm.boxed_string(text.clone());
            Ok(JsValue::Object(object))
        }
        JsValue::Int(_) | JsValue::Float(_) => {
            let number = value.as_number().unwrap_or(f64::NAN);
            let object = realm.boxed_number(number);
            Ok(JsValue::Object(object))
        }
        JsValue::Bool(flag) => {
            let object = realm.boxed_bool(*flag);
            Ok(JsValue::Object(object))
        }
        JsValue::BigInt(value) => {
            let object = realm.boxed_bigint(value.clone());
            Ok(JsValue::Object(object))
        }
        JsValue::Symbol(_) | JsValue::Undefined | JsValue::Null => {
            Err(realm.type_error("Cannot convert undefined or null to object"))
        }
    }
}

fn keys(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let source = to_object_value(realm, &arg(arguments, 0))?;
    let keys = crate::vm::proxy::enumerable_own_keys_value(realm, &source)?
        .into_iter()
        .filter_map(|key| key.to_rc_string().map(JsValue::String))
        .collect();
    Ok(JsValue::Object(realm.array(keys)))
}

fn values(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let source = to_object_value(realm, &arg(arguments, 0))?;
    let mut result = Vec::new();
    let keys = crate::vm::proxy::enumerable_own_keys_value(realm, &source)?;
    for key in keys {
        if key.to_rc_string().is_none() {
            continue;
        }
        result.push(crate::vm::get_value_property(realm, &source, &key)?);
    }
    Ok(JsValue::Object(realm.array(result)))
}

fn entries(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let source = to_object_value(realm, &arg(arguments, 0))?;
    let mut result = Vec::new();
    let keys = crate::vm::proxy::enumerable_own_keys_value(realm, &source)?;
    for key in keys {
        let Some(name) = key.to_rc_string() else {
            continue;
        };
        let value = crate::vm::get_value_property(realm, &source, &key)?;
        let entry = realm.array(vec![JsValue::String(name), value]);
        result.push(JsValue::Object(entry));
    }
    Ok(JsValue::Object(realm.array(result)))
}

fn assign(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    if target.is_nullish() {
        return Err(realm.type_error("Cannot convert undefined or null to object"));
    }
    let target = to_object_value(realm, &target)?;
    for source in arguments.iter().skip(1) {
        if source.is_nullish() {
            continue;
        }
        let source = to_object_value(realm, source)?;
        let keys = crate::vm::proxy::enumerable_own_keys_value(realm, &source)?;
        for key in keys {
            let value = crate::vm::get_value_property(realm, &source, &key)?;
            crate::vm::set_value_property(realm, &target, &key, value, true)?;
        }
    }
    Ok(target)
}

fn create(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let proto = match arg(arguments, 0) {
        JsValue::Object(object) => Some(object),
        JsValue::Null => None,
        _ => {
            return Err(realm.type_error("Object prototype may only be an Object or null"));
        }
    };
    let object = Gc::new(GcRefCell::new(crate::object::ObjectData::ordinary(proto)));
    let value = JsValue::Object(object);
    let properties = arg(arguments, 1);
    if properties.is_object() {
        define_properties(realm, &JsValue::Undefined, &[value.clone(), properties])?;
    }
    Ok(value)
}

fn get_proto_of(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = to_object(realm, arg(arguments, 0))?;
    crate::vm::proxy::get_prototype_of_value(realm, &JsValue::Object(object.to_ref()))
}

fn set_proto_of(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    let object = require_object(realm, &target)?;
    let proto = arg(arguments, 1);
    if !proto.is_object() && !proto.is_null() {
        return Err(realm.type_error("Object prototype may only be an Object or null"));
    }
    let object = JsValue::Object(object.to_ref());
    if !crate::vm::proxy::set_prototype_of_value(realm, &object, proto)? {
        return Err(realm.type_error("Cannot set prototype"));
    }
    Ok(target)
}

fn define_property(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    let object = require_object(realm, &target)?;
    let object = JsValue::Object(object.to_ref());
    let key = crate::vm::to_property_key(realm, arg(arguments, 1))?;
    let descriptor = arg(arguments, 2);
    if !descriptor.is_object() {
        return Err(realm.type_error("Property description must be an object"));
    }
    let ok = crate::vm::proxy::define_property_value(
        realm, &object, &key, &descriptor, true,
    )?;
    if !ok {
        return Err(realm.type_error("Cannot define property"));
    }
    Ok(target)
}

fn define_properties(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    let object = require_object(realm, &target)?;
    let object = JsValue::Object(object.to_ref());
    let descriptors = arg(arguments, 1);
    let _descriptors_object = require_object(realm, &descriptors)?;
    let keys = crate::vm::proxy::enumerable_own_keys_value(realm, &descriptors)?;
    for key in keys {
        let descriptor = crate::vm::get_value_property(realm, &descriptors, &key)?;
        if !descriptor.is_object() {
            return Err(realm.type_error("Property description must be an object"));
        }
        let ok = crate::vm::proxy::define_property_value(
            realm, &object, &key, &descriptor, true,
        )?;
        if !ok {
            return Err(realm.type_error("Cannot define property"));
        }
    }
    Ok(target)
}

pub(crate) fn descriptor_from_object(
    realm: &mut Realm,
    descriptor: &JsValue,
    existing: Option<Property>,
) -> JsResult<Property> {
    let object = descriptor.as_object().unwrap();
    let has = |name: &str| object.to_ref().borrow().has_own(&PropKey::from(name));
    let enumerable = if has("enumerable") {
        let value = crate::vm::get_value_property(realm, descriptor, &PropKey::from("enumerable"))?;
        crate::vm::to_boolean(&value)
    } else {
        existing
            .as_ref()
            .is_some_and(|property| property.enumerable())
    };
    let configurable = if has("configurable") {
        let value =
            crate::vm::get_value_property(realm, descriptor, &PropKey::from("configurable"))?;
        crate::vm::to_boolean(&value)
    } else {
        existing
            .as_ref()
            .is_some_and(|property| property.configurable())
    };
    let accessor = has("get") || has("set") || existing.as_ref().is_some_and(Property::is_accessor);
    if accessor {
        let get = if has("get") {
            let get = crate::vm::get_value_property(realm, descriptor, &PropKey::from("get"))?;
            if !get.is_undefined() && !get.is_function() {
                return Err(realm.type_error("Getter must be a function"));
            }
            (!get.is_undefined()).then_some(get)
        } else {
            existing.as_ref().and_then(Property::getter_owned)
        };
        let set = if has("set") {
            let set = crate::vm::get_value_property(realm, descriptor, &PropKey::from("set"))?;
            if !set.is_undefined() && !set.is_function() {
                return Err(realm.type_error("Setter must be a function"));
            }
            (!set.is_undefined()).then_some(set)
        } else {
            existing.as_ref().and_then(Property::setter_owned)
        };
        return Ok(Property::new(
            JsValue::Undefined,
            get,
            set,
            false,
            enumerable,
            configurable,
        ));
    }
    let existing = existing.filter(|property| !property.is_accessor());
    let value = if has("value") {
        crate::vm::get_value_property(realm, descriptor, &PropKey::from("value"))?
    } else {
        existing
            .as_ref()
            .map(|property| property.value.clone())
            .unwrap_or(JsValue::Undefined)
    };
    let writable = if has("writable") {
        let value = crate::vm::get_value_property(realm, descriptor, &PropKey::from("writable"))?;
        crate::vm::to_boolean(&value)
    } else {
        existing
            .as_ref()
            .is_some_and(|property| property.writable())
    };
    Ok(Property::new(
        value,
        None,
        None,
        writable,
        enumerable,
        configurable,
    ))
}

fn to_object(realm: &mut Realm, value: JsValue) -> JsResult<Object> {
    match value {
        JsValue::Object(object) => Ok(Object::from_ref(object)),
        JsValue::String(value) => Ok(Object::from_ref(realm.boxed_string(value))),
        JsValue::Int(value) => Ok(Object::from_ref(realm.boxed_number(value as f64))),
        JsValue::Float(value) => Ok(Object::from_ref(realm.boxed_number(value))),
        JsValue::Bool(value) => Ok(Object::from_ref(realm.boxed_bool(value))),
        JsValue::BigInt(value) => Ok(Object::from_ref(realm.boxed_bigint(value))),
        JsValue::Null | JsValue::Undefined => {
            Err(realm.type_error("Cannot convert undefined or null to object"))
        }
        JsValue::Symbol(_) => Err(realm.type_error("Cannot convert a Symbol to an object")),
    }
}

fn get_own_property_descriptor(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = to_object(realm, arg(arguments, 0))?;
    let key = crate::vm::to_property_key(realm, arg(arguments, 1))?;
    crate::vm::proxy::get_own_property_descriptor_value(
        realm,
        &JsValue::Object(object.to_ref()),
        &key,
    )
}

fn get_own_property_descriptors(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = to_object(realm, arg(arguments, 0))?;
    let object = JsValue::Object(object.to_ref());
    let result = realm.object();
    let keys = crate::vm::proxy::own_keys_value(realm, &object)?;
    for key in keys {
        let descriptor =
            crate::vm::proxy::get_own_property_descriptor_value(realm, &object, &key)?;
        if !descriptor.is_undefined() {
            result.borrow_mut().define(key, Property::data(descriptor));
        }
    }
    Ok(JsValue::Object(result))
}

fn get_own_property_names(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = to_object(realm, arg(arguments, 0))?;
    let object = JsValue::Object(object.to_ref());
    let keys = crate::vm::proxy::own_keys_value(realm, &object)?
        .into_iter()
        .filter_map(|key| key.to_rc_string().map(JsValue::String))
        .collect();
    Ok(JsValue::Object(realm.array(keys)))
}

fn get_own_property_symbols(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = to_object(realm, arg(arguments, 0))?;
    let object = JsValue::Object(object.to_ref());
    let symbols = crate::vm::proxy::own_keys_value(realm, &object)?
        .into_iter()
        .filter_map(|key| match key {
            PropKey::Symbol(id) => Some(JsValue::Symbol(id)),
            PropKey::Str(_) | PropKey::Index(_) => None,
        })
        .collect();
    Ok(JsValue::Object(realm.array(symbols)))
}

fn freeze(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    let object = require_object(realm, &target)?;
    let reference = object.to_ref();
    if reference.borrow().is_proxy() {
        let object_value = JsValue::Object(reference);
        if !crate::vm::proxy::prevent_extensions_value(realm, &object_value)? {
            return Err(realm.type_error("Cannot prevent extensions"));
        }
        let keys = crate::vm::proxy::own_keys_value(realm, &object_value)?;
        for key in keys {
            let descriptor = crate::vm::proxy::get_own_property_descriptor_value(
                realm,
                &object_value,
                &key,
            )?;
            if descriptor.is_undefined() {
                continue;
            }
            define_frozen_property(realm, &object_value, &key, &descriptor, true)?;
        }
        return Ok(object_value);
    }
    let mut data = reference.borrow_mut();
    data.extensible = false;
    for property in data.props.iter_mut() {
        property.set_writable(false);
        property.set_configurable(false);
    }
    drop(data);
    let _ = realm;
    Ok(JsValue::Object(reference))
}

fn define_frozen_property(
    realm: &mut Realm,
    object: &JsValue,
    key: &PropKey,
    descriptor: &JsValue,
    writable_false: bool,
) -> JsResult<()> {
    let is_accessor = descriptor_has(realm, descriptor, "get")
        || descriptor_has(realm, descriptor, "set");
    let next = realm.object();
    {
        let mut data = next.borrow_mut();
        if is_accessor {
            let get = crate::vm::get_value_property(realm, descriptor, &PropKey::from("get"))?;
            let set = crate::vm::get_value_property(realm, descriptor, &PropKey::from("set"))?;
            data.define("get", Property::data(get));
            data.define("set", Property::data(set));
        } else {
            let value = crate::vm::get_value_property(realm, descriptor, &PropKey::from("value"))?;
            data.define("value", Property::data(value));
            let writable = if writable_false {
                false
            } else {
                let writable = crate::vm::get_value_property(
                    realm,
                    descriptor,
                    &PropKey::from("writable"),
                )?;
                crate::vm::to_boolean(&writable)
            };
            data.define("writable", Property::data(JsValue::Bool(writable)));
        }
        let enumerable =
            crate::vm::get_value_property(realm, descriptor, &PropKey::from("enumerable"))?;
        data.define("enumerable", Property::data(enumerable));
        data.define("configurable", Property::data(JsValue::Bool(false)));
    }
    let next = JsValue::Object(next);
    let ok = crate::vm::proxy::define_property_value(realm, object, key, &next, true)?;
    if !ok {
        return Err(realm.type_error("Cannot redefine property"));
    }
    Ok(())
}

fn descriptor_has(realm: &mut Realm, descriptor: &JsValue, key: &str) -> bool {
    match crate::vm::get_value_property(realm, descriptor, &PropKey::from(key)) {
        Ok(value) => !value.is_undefined(),
        Err(_) => false,
    }
}

fn is_frozen(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    let object = require_object(realm, &target)?;
    let reference = object.to_ref();
    if reference.borrow().is_proxy() {
        let object_value = JsValue::Object(reference);
        if crate::vm::proxy::is_extensible_value(realm, &object_value)? {
            return Ok(JsValue::Bool(false));
        }
        let keys = crate::vm::proxy::own_keys_value(realm, &object_value)?;
        for key in keys {
            let descriptor = crate::vm::proxy::get_own_property_descriptor_value(
                realm,
                &object_value,
                &key,
            )?;
            if descriptor.is_undefined() {
                continue;
            }
            let configurable = crate::vm::get_value_property(
                realm,
                &descriptor,
                &PropKey::from("configurable"),
            )?;
            if crate::vm::to_boolean(&configurable) {
                return Ok(JsValue::Bool(false));
            }
            if descriptor_has(realm, &descriptor, "get") || descriptor_has(realm, &descriptor, "set")
            {
                continue;
            }
            let writable = crate::vm::get_value_property(
                realm,
                &descriptor,
                &PropKey::from("writable"),
            )?;
            if crate::vm::to_boolean(&writable) {
                return Ok(JsValue::Bool(false));
            }
        }
        return Ok(JsValue::Bool(true));
    }
    let data = reference.borrow();
    let frozen = !data.extensible
        && data
            .props
            .iter()
            .all(|property| !property.writable() && !property.configurable());
    Ok(JsValue::Bool(frozen))
}

fn seal(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    let object = require_object(realm, &target)?;
    let reference = object.to_ref();
    if reference.borrow().is_proxy() {
        let object_value = JsValue::Object(reference);
        if !crate::vm::proxy::prevent_extensions_value(realm, &object_value)? {
            return Err(realm.type_error("Cannot prevent extensions"));
        }
        let keys = crate::vm::proxy::own_keys_value(realm, &object_value)?;
        for key in keys {
            let descriptor = crate::vm::proxy::get_own_property_descriptor_value(
                realm,
                &object_value,
                &key,
            )?;
            if descriptor.is_undefined() {
                continue;
            }
            define_frozen_property(realm, &object_value, &key, &descriptor, false)?;
        }
        return Ok(object_value);
    }
    let mut data = reference.borrow_mut();
    data.extensible = false;
    for property in data.props.iter_mut() {
        property.set_configurable(false);
    }
    drop(data);
    let _ = realm;
    Ok(JsValue::Object(reference))
}

fn is_sealed(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    let object = require_object(realm, &target)?;
    let reference = object.to_ref();
    if reference.borrow().is_proxy() {
        let object_value = JsValue::Object(reference);
        if crate::vm::proxy::is_extensible_value(realm, &object_value)? {
            return Ok(JsValue::Bool(false));
        }
        let keys = crate::vm::proxy::own_keys_value(realm, &object_value)?;
        for key in keys {
            let descriptor = crate::vm::proxy::get_own_property_descriptor_value(
                realm,
                &object_value,
                &key,
            )?;
            if descriptor.is_undefined() {
                continue;
            }
            let configurable = crate::vm::get_value_property(
                realm,
                &descriptor,
                &PropKey::from("configurable"),
            )?;
            if crate::vm::to_boolean(&configurable) {
                return Ok(JsValue::Bool(false));
            }
        }
        return Ok(JsValue::Bool(true));
    }
    let data = reference.borrow();
    let sealed = !data.extensible && data.props.iter().all(|property| !property.configurable());
    Ok(JsValue::Bool(sealed))
}

fn prevent_extensions(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    let object = require_object(realm, &target)?;
    let object = JsValue::Object(object.to_ref());
    if !crate::vm::proxy::prevent_extensions_value(realm, &object)? {
        return Err(realm.type_error("Cannot prevent extensions"));
    }
    Ok(target)
}

fn is_extensible(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = require_object(realm, &arg(arguments, 0))?;
    let object = JsValue::Object(object.to_ref());
    Ok(JsValue::Bool(crate::vm::proxy::is_extensible_value(
        realm, &object,
    )?))
}

fn is(_realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    Ok(JsValue::Bool(crate::vm::same_value(
        &arg(arguments, 0),
        &arg(arguments, 1),
    )))
}

fn from_entries(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let entries = crate::vm::iterable_items(realm, arg(arguments, 0))?;
    let object = realm.object();
    for entry in entries {
        let values = crate::vm::iterable_items(realm, entry)?;
        if values.len() >= 2 {
            let key = crate::vm::to_property_key(realm, values[0].clone())?;
            object
                .borrow_mut()
                .define(key, Property::data(values[1].clone()));
        }
    }
    Ok(JsValue::Object(object))
}

fn has_own(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = require_object(realm, &arg(arguments, 0))?;
    let object = JsValue::Object(object.to_ref());
    let key = crate::vm::to_property_key(realm, arg(arguments, 1))?;
    Ok(JsValue::Bool(crate::vm::proxy::has_own_value(
        realm, &object, &key,
    )?))
}
