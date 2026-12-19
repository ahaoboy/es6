//! Proxy exotic object traps (ES2022 10.5).
//!
//! Each trap fetches a handler method with `GetMethod`, calls it with the
//! handler as `this`, and validates the result type. When a trap is absent the
//! operation is forwarded to the proxy target with the proxy as receiver.

use super::call::{call_value, construct_value, get_property_receiver};
use super::property::{get_value_property, set_value_property};
use crate::gc::Gc;
use crate::object::{ObjectKind, ObjRef, PropKey, Property};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

pub(crate) enum ProxyState {
    NotProxy,
    Revoked,
    Active(ObjRef, ObjRef),
}

pub(crate) fn proxy_state(object: &ObjRef) -> ProxyState {
    let data = object.borrow();
    match &data.kind {
        ObjectKind::Proxy(proxy) => match (&proxy.target, &proxy.handler) {
            (Some(target), Some(handler)) => ProxyState::Active(target.clone(), handler.clone()),
            _ => ProxyState::Revoked,
        },
        _ => ProxyState::NotProxy,
    }
}

fn revoked(realm: &Realm, operation: &str) -> JsValue {
    realm.type_error(format!(
        "Cannot perform '{operation}' on a proxy that has been revoked"
    ))
}

fn key_value(key: &PropKey) -> JsValue {
    match key {
        PropKey::Str(text) => JsValue::String(text.clone()),
        PropKey::Index(index) => JsValue::string(index.to_string()),
        PropKey::Symbol(id) => JsValue::Symbol(*id),
    }
}

fn get_trap(realm: &mut Realm, handler: &ObjRef, name: &str) -> JsResult<Option<JsValue>> {
    let trap = get_value_property(
        realm,
        &JsValue::Object(handler.clone()),
        &PropKey::from(name),
    )?;
    if trap.is_nullish() {
        return Ok(None);
    }
    if trap.is_function() {
        return Ok(Some(trap));
    }
    Err(realm.type_error(format!("Proxy trap '{name}' is not a function")))
}

fn call_trap(
    realm: &mut Realm,
    handler: &ObjRef,
    trap: JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    call_value(
        realm,
        trap,
        JsValue::Object(handler.clone()),
        arguments,
    )
}

/// `[[Get]]` on a proxy.
pub(crate) fn proxy_get(
    realm: &mut Realm,
    object: &ObjRef,
    key: &PropKey,
    receiver: &JsValue,
) -> JsResult<JsValue> {
    let (target, handler) = match proxy_state(object) {
        ProxyState::Active(target, handler) => (target, handler),
        ProxyState::Revoked => return Err(revoked(realm, "get")),
        ProxyState::NotProxy => {
            return get_property_receiver(
                realm,
                &JsValue::Object(object.clone()),
                key,
                receiver,
            );
        }
    };
    let target_value = JsValue::Object(target.clone());
    if let Some(trap) = get_trap(realm, &handler, "get")? {
        let result = call_trap(
            realm,
            &handler,
            trap,
            &[target_value, key_value(key), receiver.clone()],
        )?;
        // ES2022 10.5.8 invariant: non-configurable, non-writable own data
        // properties must report the same value through the trap.
        let invariant = {
            let data = target.borrow();
            match data.get_own(key) {
                Some(property) => {
                    if !property.configurable()
                        && !property.is_accessor()
                        && !property.writable()
                    {
                        Some(property.value.clone())
                    } else {
                        None
                    }
                }
                None => None,
            }
        };
        if let Some(expected) = invariant
            && !crate::coerce::same_value(&expected, &result)
        {
            return Err(realm.type_error(
                "Proxy get trap returned a different value for a non-configurable property",
            ));
        }
        return Ok(result);
    }
    get_property_receiver(realm, &target_value, key, receiver)
}

/// `[[Set]]` on a proxy. Returns whether the operation succeeded.
#[allow(clippy::too_many_arguments)]
pub(crate) fn proxy_set(
    realm: &mut Realm,
    object: &ObjRef,
    key: &PropKey,
    value: JsValue,
    receiver: &JsValue,
    strict: bool,
) -> JsResult<bool> {
    let (target, handler) = match proxy_state(object) {
        ProxyState::Active(target, handler) => (target, handler),
        ProxyState::Revoked => return Err(revoked(realm, "set")),
        ProxyState::NotProxy => {
            set_value_property(
                realm,
                &JsValue::Object(object.clone()),
                key,
                value,
                strict,
            )?;
            return Ok(true);
        }
    };
    let target_value = JsValue::Object(target.clone());
    if let Some(trap) = get_trap(realm, &handler, "set")? {
        let result = call_trap(
            realm,
            &handler,
            trap,
            &[target_value, key_value(key), value.clone(), receiver.clone()],
        )?;
        let success = crate::vm::to_boolean(&result);
        if success {
            let data = target.borrow();
            if let Some(property) = data.get_own(key)
                && !property.configurable()
            {
                if property.is_accessor() {
                    if property.setter_owned().is_none() {
                        return Err(realm.type_error(
                            "Proxy set trap succeeded for a non-configurable accessor without a setter",
                        ));
                    }
                } else if !property.writable()
                    && !crate::coerce::same_value(&property.value, &value)
                {
                    return Err(realm.type_error(
                        "Proxy set trap changed a non-configurable, non-writable property",
                    ));
                }
            }
        } else if strict {
            return Err(realm.type_error("Proxy set trap returned false"));
        }
        return Ok(success);
    }
    set_value_property(
        realm,
        &target_value,
        key,
        value,
        strict,
    )?;
    Ok(true)
}

/// `[[HasProperty]]` on any value; primitives are false.
pub(crate) fn has_property_value(
    realm: &mut Realm,
    value: &JsValue,
    key: &PropKey,
) -> JsResult<bool> {
    let JsValue::Object(object) = value else {
        return Ok(false);
    };
    if object.get_unchecked().is_proxy() {
        return match proxy_state(object) {
            ProxyState::Revoked => Err(revoked(realm, "has")),
            ProxyState::Active(target, handler) => {
                proxy_has_active(realm, &target, &handler, key)
            }
            ProxyState::NotProxy => Ok(false),
        };
    }
    let data = object.borrow();
    if data.has_own(key) {
        return Ok(true);
    }
    let prototype = data.prototype.clone();
    drop(data);
    match prototype {
        Some(prototype) => has_property_value(realm, &JsValue::Object(prototype), key),
        None => Ok(false),
    }
}

fn proxy_has_active(
    realm: &mut Realm,
    target: &ObjRef,
    handler: &ObjRef,
    key: &PropKey,
) -> JsResult<bool> {
    if let Some(trap) = get_trap(realm, handler, "has")? {
        let result = call_trap(
            realm,
            handler,
            trap,
            &[JsValue::Object(target.clone()), key_value(key)],
        )?;
        let found = crate::vm::to_boolean(&result);
        // Non-configurable own properties must be reported as present.
        if !found {
            let data = target.borrow();
            if let Some(property) = data.get_own(key)
                && !property.configurable()
            {
                return Err(realm.type_error(
                    "Proxy has trap returned false for a non-configurable property",
                ));
            }
            if !data.extensible && data.has_own(key) {
                return Err(realm.type_error(
                    "Proxy has trap returned false for a property of a non-extensible target",
                ));
            }
        }
        return Ok(found);
    }
    has_property_value(realm, &JsValue::Object(target.clone()), key)
}

/// `[[GetOwnProperty]]` returning true when the key exists.
pub(crate) fn has_own_value(
    realm: &mut Realm,
    value: &JsValue,
    key: &PropKey,
) -> JsResult<bool> {
    let JsValue::Object(object) = value else {
        return Ok(false);
    };
    if object.get_unchecked().is_proxy() {
        let descriptor = get_own_property_descriptor_value(realm, value, key)?;
        return Ok(!descriptor.is_undefined());
    }
    Ok(object.get_unchecked().has_own(key))
}

/// `[[Delete]]` on any value.
pub(crate) fn delete_property_value(
    realm: &mut Realm,
    value: &JsValue,
    key: &PropKey,
) -> JsResult<bool> {
    let JsValue::Object(object) = value else {
        return Ok(true);
    };
    match proxy_state(object) {
        ProxyState::Revoked => Err(revoked(realm, "deleteProperty")),
        ProxyState::Active(target, handler) => {
            if let Some(trap) = get_trap(realm, &handler, "deleteProperty")? {
                let result = call_trap(
                    realm,
                    &handler,
                    trap,
                    &[JsValue::Object(target.clone()), key_value(key)],
                )?;
                let deleted = crate::vm::to_boolean(&result);
                if deleted {
                    let data = target.borrow();
                    if let Some(property) = data.get_own(key)
                        && !property.configurable()
                    {
                        return Err(realm.type_error(
                            "Proxy deleteProperty trap reported success for a non-configurable property",
                        ));
                    }
                    if !data.extensible && data.get_own(key).is_some() {
                        return Err(realm.type_error(
                            "Proxy deleteProperty trap reported success for a non-extensible target",
                        ));
                    }
                }
                return Ok(deleted);
            }
            delete_property_value(realm, &JsValue::Object(target), key)
        }
        ProxyState::NotProxy => Ok(object.borrow_mut().delete_property(key)),
    }
}

/// `[[OwnPropertyKeys]]`.
pub(crate) fn own_keys_value(realm: &mut Realm, value: &JsValue) -> JsResult<Vec<PropKey>> {
    let JsValue::Object(object) = value else {
        return Ok(Vec::new());
    };
    match proxy_state(object) {
        ProxyState::Revoked => Err(revoked(realm, "ownKeys")),
        ProxyState::Active(target, handler) => {
            if let Some(trap) = get_trap(realm, &handler, "ownKeys")? {
                let result = call_trap(
                    realm,
                    &handler,
                    trap,
                    &[JsValue::Object(target.clone())],
                )?;
                if !result.is_object() {
                    return Err(realm.type_error("Proxy ownKeys trap must return an object"));
                }
                let items = super::iter::iterable_items(realm, result)?;
                let mut keys = Vec::with_capacity(items.len());
                for item in items {
                    let key = crate::vm::to_property_key(realm, item)?;
                    if keys.contains(&key) {
                        return Err(realm.type_error("Proxy ownKeys trap returned duplicate keys"));
                    }
                    keys.push(key);
                }
                let target_value = JsValue::Object(target.clone());
                let extensible = is_extensible_value(realm, &target_value)?;
                let target_keys = own_keys_value(realm, &target_value)?;
                for target_key in &target_keys {
                    let descriptor =
                        get_own_property_descriptor_value(realm, &target_value, target_key)?;
                    let configurable = if descriptor.is_undefined() {
                        true
                    } else {
                        let value = get_value_property(
                            realm,
                            &descriptor,
                            &PropKey::from("configurable"),
                        )?;
                        crate::vm::to_boolean(&value)
                    };
                    if !extensible && !keys.contains(target_key) {
                        return Err(realm.type_error(
                            "Proxy ownKeys trap omitted a key of a non-extensible target",
                        ));
                    }
                    if !configurable && !keys.contains(target_key) {
                        return Err(realm.type_error(
                            "Proxy ownKeys trap omitted a non-configurable property",
                        ));
                    }
                }
                if !extensible {
                    for key in &keys {
                        if !target_keys.contains(key) {
                            return Err(realm.type_error(
                                "Proxy ownKeys trap reported an extra key for a non-extensible target",
                            ));
                        }
                    }
                }
                Ok(keys)
            } else {
                own_keys_value(realm, &JsValue::Object(target))
            }
        }
        ProxyState::NotProxy => Ok(object.borrow().own_keys()),
    }
}

/// Enumerable own string keys (used by `Object.keys`, `for...in`, spread).
pub(crate) fn enumerable_own_keys_value(
    realm: &mut Realm,
    value: &JsValue,
) -> JsResult<Vec<PropKey>> {
    let keys = own_keys_value(realm, value)?;
    let mut result = Vec::new();
    for key in keys {
        let descriptor = get_own_property_descriptor_value(realm, value, &key)?;
        if descriptor.is_undefined() {
            continue;
        }
        let enumerable = get_value_property(
            realm,
            &descriptor,
            &PropKey::from("enumerable"),
        )?;
        if crate::vm::to_boolean(&enumerable) {
            result.push(key);
        }
    }
    Ok(result)
}

fn descriptor_data(
    realm: &Realm,
    value: JsValue,
    writable: bool,
    enumerable: bool,
    configurable: bool,
) -> JsValue {
    let descriptor = realm.object();
    {
        let mut data = descriptor.borrow_mut();
        data.define("value", Property::data(value));
        data.define("writable", Property::data(JsValue::Bool(writable)));
        data.define("enumerable", Property::data(JsValue::Bool(enumerable)));
        data.define("configurable", Property::data(JsValue::Bool(configurable)));
    }
    JsValue::Object(descriptor)
}

fn descriptor_accessor(
    realm: &Realm,
    get: Option<JsValue>,
    set: Option<JsValue>,
    enumerable: bool,
    configurable: bool,
) -> JsValue {
    let descriptor = realm.object();
    {
        let mut data = descriptor.borrow_mut();
        data.define("get", Property::data(get.unwrap_or(JsValue::Undefined)));
        data.define("set", Property::data(set.unwrap_or(JsValue::Undefined)));
        data.define("enumerable", Property::data(JsValue::Bool(enumerable)));
        data.define("configurable", Property::data(JsValue::Bool(configurable)));
    }
    JsValue::Object(descriptor)
}

/// `[[GetOwnProperty]]` producing a descriptor object or undefined.
pub(crate) fn get_own_property_descriptor_value(
    realm: &mut Realm,
    value: &JsValue,
    key: &PropKey,
) -> JsResult<JsValue> {
    let JsValue::Object(object) = value else {
        return Ok(JsValue::Undefined);
    };
    match proxy_state(object) {
        ProxyState::Revoked => return Err(revoked(realm, "getOwnPropertyDescriptor")),
        ProxyState::Active(target, handler) => {
            if let Some(trap) = get_trap(realm, &handler, "getOwnPropertyDescriptor")? {
                let result = call_trap(
                    realm,
                    &handler,
                    trap,
                    &[JsValue::Object(target.clone()), key_value(key)],
                )?;
                if !result.is_undefined() && !result.is_object() {
                    return Err(realm.type_error(
                        "Proxy getOwnPropertyDescriptor trap must return an object or undefined",
                    ));
                }
                let target_value = JsValue::Object(target.clone());
                let target_descriptor =
                    get_own_property_descriptor_value(realm, &target_value, key)?;
                let extensible = if target_descriptor.is_undefined() || result.is_undefined() {
                    is_extensible_value(realm, &target_value)?
                } else {
                    true
                };
                let descriptor_field = |realm: &mut Realm, value: &JsValue, name: &str| {
                    get_value_property(realm, value, &PropKey::from(name))
                };
                let target_configurable = if target_descriptor.is_undefined() {
                    true
                } else {
                    let value =
                        descriptor_field(realm, &target_descriptor, "configurable")?;
                    crate::vm::to_boolean(&value)
                };
                if result.is_undefined() {
                    if !target_descriptor.is_undefined()
                        && (!target_configurable || !extensible)
                    {
                        return Err(realm.type_error(
                            "Proxy getOwnPropertyDescriptor trap hid a target property",
                        ));
                    }
                } else {
                    let result_configurable =
                        descriptor_field(realm, &result, "configurable")?;
                    let result_configurable = crate::vm::to_boolean(&result_configurable);
                    if target_descriptor.is_undefined() {
                        if !extensible || !result_configurable {
                            return Err(realm.type_error(
                                "Proxy getOwnPropertyDescriptor trap reported a missing property",
                            ));
                        }
                    } else {
                        if !target_configurable && result_configurable {
                            return Err(realm.type_error(
                                "Proxy getOwnPropertyDescriptor trap changed configurability",
                            ));
                        }
                        if !target_configurable {
                            let target_get =
                                descriptor_field(realm, &target_descriptor, "get")?;
                            let target_set =
                                descriptor_field(realm, &target_descriptor, "set")?;
                            let target_is_accessor =
                                !target_get.is_undefined() || !target_set.is_undefined();
                            if !target_is_accessor {
                                let target_writable =
                                    descriptor_field(realm, &target_descriptor, "writable")?;
                                let target_writable =
                                    crate::vm::to_boolean(&target_writable);
                                if !target_writable {
                                    let result_get = descriptor_field(realm, &result, "get")?;
                                    let result_set = descriptor_field(realm, &result, "set")?;
                                    if !result_get.is_undefined() || !result_set.is_undefined() {
                                        return Err(realm.type_error(
                                            "Proxy getOwnPropertyDescriptor trap reported an accessor for a data property",
                                        ));
                                    }
                                    let result_writable =
                                        descriptor_field(realm, &result, "writable")?;
                                    if crate::vm::to_boolean(&result_writable) {
                                        return Err(realm.type_error(
                                            "Proxy getOwnPropertyDescriptor trap made a non-writable property writable",
                                        ));
                                    }
                                    let target_value_field =
                                        descriptor_field(realm, &target_descriptor, "value")?;
                                    let result_value = descriptor_field(realm, &result, "value")?;
                                    if !crate::coerce::same_value(
                                        &target_value_field,
                                        &result_value,
                                    ) {
                                        return Err(realm.type_error(
                                            "Proxy getOwnPropertyDescriptor trap changed a non-configurable property value",
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }
                return Ok(result);
            }
            return get_own_property_descriptor_value(realm, &JsValue::Object(target), key);
        }
        ProxyState::NotProxy => {}
    }
    let data = object.borrow();
    if let Some(property) = data.get_own(key) {
        return Ok(if property.is_accessor() {
            descriptor_accessor(
                realm,
                property.getter_owned(),
                property.setter_owned(),
                property.enumerable(),
                property.configurable(),
            )
        } else {
            descriptor_data(
                realm,
                property.value.clone(),
                property.writable(),
                property.enumerable(),
                property.configurable(),
            )
        });
    }
    let Some(value) = data.get_own_value(key) else {
        return Ok(JsValue::Undefined);
    };
    let descriptor = match (&data.kind, key.index(), key.as_str()) {
        (ObjectKind::Array(_), _, Some("length")) => {
            descriptor_data(realm, value, true, false, false)
        }
        (ObjectKind::Array(_), Some(_), _) => descriptor_data(realm, value, true, true, true),
        (ObjectKind::BoxedString(_), Some(_), _) => descriptor_data(realm, value, false, true, false),
        (ObjectKind::BoxedString(_), _, Some("length")) => {
            descriptor_data(realm, value, false, false, false)
        }
        (ObjectKind::TypedArray(_), _, Some("length" | "byteLength" | "byteOffset" | "buffer")) => {
            descriptor_data(realm, value, false, false, false)
        }
        (ObjectKind::TypedArray(_), Some(_), _) => descriptor_data(realm, value, true, true, false),
        _ => descriptor_data(realm, value, true, true, true),
    };
    Ok(descriptor)
}

/// `[[GetPrototypeOf]]` on any object value.
pub(crate) fn get_prototype_of_value(realm: &mut Realm, value: &JsValue) -> JsResult<JsValue> {
    let JsValue::Object(object) = value else {
        return Ok(JsValue::Null);
    };
    match proxy_state(object) {
        ProxyState::Revoked => Err(revoked(realm, "getPrototypeOf")),
        ProxyState::Active(target, handler) => {
            if let Some(trap) = get_trap(realm, &handler, "getPrototypeOf")? {
                let result = call_trap(
                    realm,
                    &handler,
                    trap,
                    &[JsValue::Object(target.clone())],
                )?;
                if !result.is_object() && !result.is_null() {
                    return Err(realm.type_error(
                        "Proxy getPrototypeOf trap must return an object or null",
                    ));
                }
                let target_value = JsValue::Object(target.clone());
                if !is_extensible_value(realm, &target_value)? {
                    let actual = get_prototype_of_value(realm, &target_value)?;
                    if !crate::coerce::strict_equals(&actual, &result) {
                        return Err(realm.type_error(
                            "Proxy getPrototypeOf trap disagrees with a non-extensible target",
                        ));
                    }
                }
                return Ok(result);
            }
            get_prototype_of_value(realm, &JsValue::Object(target))
        }
        ProxyState::NotProxy => {
            let data = object.borrow();
            Ok(data
                .prototype
                .clone()
                .map(JsValue::Object)
                .unwrap_or(JsValue::Null))
        }
    }
}

/// `[[SetPrototypeOf]]`; returns false when refused.
pub(crate) fn set_prototype_of_value(
    realm: &mut Realm,
    value: &JsValue,
    prototype: JsValue,
) -> JsResult<bool> {
    let JsValue::Object(object) = value else {
        return Ok(false);
    };
    match proxy_state(object) {
        ProxyState::Revoked => Err(revoked(realm, "setPrototypeOf")),
        ProxyState::Active(target, handler) => {
            if let Some(trap) = get_trap(realm, &handler, "setPrototypeOf")? {
                let prototype_value = prototype.clone();
                let result = call_trap(
                    realm,
                    &handler,
                    trap,
                    &[JsValue::Object(target.clone()), prototype],
                )?;
                let success = crate::vm::to_boolean(&result);
                if success {
                    let target_value = JsValue::Object(target.clone());
                    if !is_extensible_value(realm, &target_value)? {
                        let actual = get_prototype_of_value(realm, &target_value)?;
                        if !crate::coerce::strict_equals(&actual, &prototype_value) {
                            return Err(realm.type_error(
                                "Proxy setPrototypeOf trap disagrees with a non-extensible target",
                            ));
                        }
                    }
                }
                return Ok(success);
            }
            set_prototype_of_value(realm, &JsValue::Object(target), prototype)
        }
        ProxyState::NotProxy => {
            let proto = match prototype {
                JsValue::Object(proto) => Some(proto),
                JsValue::Null => None,
                _ => {
                    return Err(realm.type_error(
                        "Object prototype may only be an Object or null",
                    ));
                }
            };
            if let Some(proto) = &proto
                && crate::object::would_create_cycle(object, proto)
            {
                return Err(realm.type_error("Cyclic prototype chain"));
            }
            object.borrow_mut().set_proto(proto);
            Ok(true)
        }
    }
}

/// `[[IsExtensible]]`.
pub(crate) fn is_extensible_value(realm: &mut Realm, value: &JsValue) -> JsResult<bool> {
    let JsValue::Object(object) = value else {
        return Ok(false);
    };
    match proxy_state(object) {
        ProxyState::Revoked => Err(revoked(realm, "isExtensible")),
        ProxyState::Active(target, handler) => {
            if let Some(trap) = get_trap(realm, &handler, "isExtensible")? {
                let result = call_trap(
                    realm,
                    &handler,
                    trap,
                    &[JsValue::Object(target.clone())],
                )?;
                let reported = crate::vm::to_boolean(&result);
                let actual = is_extensible_value(realm, &JsValue::Object(target))?;
                if reported != actual {
                    return Err(realm.type_error(
                        "Proxy isExtensible trap result does not match target",
                    ));
                }
                return Ok(reported);
            }
            is_extensible_value(realm, &JsValue::Object(target))
        }
        ProxyState::NotProxy => Ok(object.borrow().extensible),
    }
}

/// `[[PreventExtensions]]`.
pub(crate) fn prevent_extensions_value(realm: &mut Realm, value: &JsValue) -> JsResult<bool> {
    let JsValue::Object(object) = value else {
        return Ok(false);
    };
    match proxy_state(object) {
        ProxyState::Revoked => Err(revoked(realm, "preventExtensions")),
        ProxyState::Active(target, handler) => {
            if let Some(trap) = get_trap(realm, &handler, "preventExtensions")? {
                let result = call_trap(
                    realm,
                    &handler,
                    trap,
                    &[JsValue::Object(target.clone())],
                )?;
                let reported = crate::vm::to_boolean(&result);
                if reported {
                    let actual = is_extensible_value(realm, &JsValue::Object(target))?;
                    if actual {
                        return Err(realm.type_error(
                            "Proxy preventExtensions trap succeeded while target is still extensible",
                        ));
                    }
                }
                return Ok(reported);
            }
            prevent_extensions_value(realm, &JsValue::Object(target))
        }
        ProxyState::NotProxy => {
            object.borrow_mut().extensible = false;
            Ok(true)
        }
    }
}

/// `[[DefineOwnProperty]]`; returns false when refused.
pub(crate) fn define_property_value(
    realm: &mut Realm,
    value: &JsValue,
    key: &PropKey,
    descriptor: &JsValue,
    strict: bool,
) -> JsResult<bool> {
    let JsValue::Object(object) = value else {
        return Ok(false);
    };
    match proxy_state(object) {
        ProxyState::Revoked => return Err(revoked(realm, "defineProperty")),
        ProxyState::Active(target, handler) => {
            if let Some(trap) = get_trap(realm, &handler, "defineProperty")? {
                let result = call_trap(
                    realm,
                    &handler,
                    trap,
                    &[
                        JsValue::Object(target.clone()),
                        key_value(key),
                        descriptor.clone(),
                    ],
                )?;
                let success = crate::vm::to_boolean(&result);
                if !success && strict {
                    return Err(realm.type_error("Proxy defineProperty trap returned false"));
                }
                return Ok(success);
            }
            return define_property_value(realm, &JsValue::Object(target), key, descriptor, strict);
        }
        ProxyState::NotProxy => {}
    }
    if !descriptor.is_object() {
        return Err(realm.type_error("Property description must be an object"));
    }
    let existing = object.borrow().get_own(key).cloned();
    let property =
        crate::builtins::object::descriptor_from_object(realm, descriptor, existing)?;
    let mut data = object.borrow_mut();
    if !data.extensible && data.get_own(key).is_none() {
        if strict {
            return Err(realm.type_error("Cannot define property on non-extensible object"));
        }
        return Ok(false);
    }
    data.define(key.clone(), property);
    Ok(true)
}

/// `[[Call]]` for a callable proxy.
pub(crate) fn proxy_apply(
    realm: &mut Realm,
    object: &ObjRef,
    this: JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let (target, handler) = match proxy_state(object) {
        ProxyState::Active(target, handler) => (target, handler),
        ProxyState::Revoked => return Err(revoked(realm, "apply")),
        ProxyState::NotProxy => {
            return call_value(
                realm,
                JsValue::Object(object.clone()),
                this,
                arguments,
            );
        }
    };
    if !target.borrow().is_callable() {
        return Err(realm.type_error("Proxy target is not callable"));
    }
    let target_value = JsValue::Object(target);
    if let Some(trap) = get_trap(realm, &handler, "apply")? {
        let args_array = JsValue::Object(realm.array(arguments.to_vec()));
        return call_trap(
            realm,
            &handler,
            trap,
            &[target_value, this, args_array],
        );
    }
    call_value(realm, target_value, this, arguments)
}

fn is_constructor_value(value: &JsValue) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    let reference = object.to_ref();
    match &reference.borrow().kind {
        ObjectKind::Function(function) => {
            if function.bound.is_some() {
                return true;
            }
            if let Some(def) = &function.def {
                return !def.is_arrow && !def.is_async;
            }
            true
        }
        ObjectKind::Proxy(proxy) => proxy
            .target
            .as_ref()
            .is_some_and(|target| is_constructor_value(&JsValue::Object(target.clone()))),
        _ => false,
    }
}

/// `[[Construct]]` for a callable proxy.
pub(crate) fn proxy_construct(
    realm: &mut Realm,
    object: &ObjRef,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let (target, handler) = match proxy_state(object) {
        ProxyState::Active(target, handler) => (target, handler),
        ProxyState::Revoked => return Err(revoked(realm, "construct")),
        ProxyState::NotProxy => {
            return construct_value(realm, JsValue::Object(object.clone()), arguments);
        }
    };
    let target_value = JsValue::Object(target);
    if !is_constructor_value(&target_value) {
        return Err(realm.type_error("Proxy target is not a constructor"));
    }
    if let Some(trap) = get_trap(realm, &handler, "construct")? {
        let args_array = JsValue::Object(realm.array(arguments.to_vec()));
        let new_target = JsValue::Object(object.clone());
        let result = call_trap(
            realm,
            &handler,
            trap,
            &[target_value, args_array, new_target],
        )?;
        if !result.is_object() {
            return Err(realm.type_error("Proxy construct trap must return an object"));
        }
        return Ok(result);
    }
    construct_value(realm, target_value, arguments)
}

pub(crate) fn revoke_proxy(realm: &mut Realm, object: &ObjRef) -> JsResult<()> {
    let mut data = object.borrow_mut();
    match &mut data.kind {
        ObjectKind::Proxy(proxy) => {
            proxy.target = None;
            proxy.handler = None;
            Ok(())
        }
        _ => Err(realm.type_error("Proxy.revocable target is not a proxy")),
    }
}

/// Used by `Object.prototype.isPrototypeOf` and `instanceof`.
pub(crate) fn prototype_chain_contains(
    realm: &mut Realm,
    mut value: JsValue,
    prototype: &ObjRef,
) -> JsResult<bool> {
    loop {
        let JsValue::Object(object) = value else {
            return Ok(false);
        };
        let proto = get_prototype_of_value(realm, &JsValue::Object(object))?;
        match proto {
            JsValue::Object(next) => {
                if Gc::ptr_eq(&next, prototype) {
                    return Ok(true);
                }
                value = JsValue::Object(next);
            }
            _ => return Ok(false),
        }
    }
}

