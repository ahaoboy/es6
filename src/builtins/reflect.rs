use super::*;

// QuickJS: JS_AddIntrinsicReflect / js_reflect_* (quickjs.c).
pub fn install(realm: &mut Realm) {
    let global = realm.global.clone();
    let reflect = realm.object();
    let target = reflect.clone();
    define_method(realm, &target, "get", 2, reflect_get);
    define_method(realm, &target, "set", 3, reflect_set);
    define_method(realm, &target, "has", 2, reflect_has);
    define_method(realm, &target, "deleteProperty", 2, reflect_delete);
    define_method(realm, &target, "ownKeys", 1, reflect_own_keys);
    define_method(
        realm,
        &target,
        "getOwnPropertyDescriptor",
        2,
        reflect_get_descriptor,
    );
    define_method(realm, &target, "defineProperty", 3, reflect_define);
    define_method(realm, &target, "getPrototypeOf", 1, reflect_get_proto);
    define_method(realm, &target, "setPrototypeOf", 2, reflect_set_proto);
    define_method(realm, &target, "isExtensible", 1, reflect_is_extensible);
    define_method(
        realm,
        &target,
        "preventExtensions",
        1,
        reflect_prevent_extensions,
    );
    define_method(realm, &target, "apply", 3, reflect_apply);
    define_method(realm, &target, "construct", 2, reflect_construct);
    define_value(&global, "Reflect", JsValue::Object(reflect));
}

fn require_target(realm: &Realm, value: &JsValue, name: &str) -> JsResult<()> {
    if value.is_object() {
        Ok(())
    } else {
        Err(realm.type_error(format!("Reflect.{name} target must be an object")))
    }
}

fn reflect_get(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "get")?;
    let key = crate::vm::to_property_key(realm, arg(arguments, 1))?;
    let receiver = if arguments.len() > 2 {
        arg(arguments, 2)
    } else {
        target.clone()
    };
    crate::vm::get_property_receiver(realm, &target, &key, &receiver)
}

fn reflect_set(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "set")?;
    let key = crate::vm::to_property_key(realm, arg(arguments, 1))?;
    let value = arg(arguments, 2);
    let receiver = if arguments.len() > 3 {
        arg(arguments, 3)
    } else {
        target.clone()
    };
    let JsValue::Object(object) = &target else {
        unreachable!()
    };
    let success = crate::vm::proxy::proxy_set(
        realm,
        object,
        &key,
        value,
        &receiver,
        false,
    )?;
    Ok(JsValue::Bool(success))
}

fn reflect_has(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "has")?;
    let key = crate::vm::to_property_key(realm, arg(arguments, 1))?;
    Ok(JsValue::Bool(crate::vm::proxy::has_property_value(
        realm, &target, &key,
    )?))
}

fn reflect_delete(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "deleteProperty")?;
    let key = crate::vm::to_property_key(realm, arg(arguments, 1))?;
    Ok(JsValue::Bool(crate::vm::proxy::delete_property_value(
        realm, &target, &key,
    )?))
}

fn reflect_own_keys(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "ownKeys")?;
    let keys = crate::vm::proxy::own_keys_value(realm, &target)?
        .into_iter()
        .map(|key| match key {
            crate::object::PropKey::Str(text) => JsValue::String(text),
            crate::object::PropKey::Index(index) => JsValue::string(index.to_string()),
            crate::object::PropKey::Symbol(id) => JsValue::Symbol(id),
        })
        .collect();
    Ok(JsValue::Object(realm.array(keys)))
}

fn reflect_get_descriptor(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "getOwnPropertyDescriptor")?;
    let key = crate::vm::to_property_key(realm, arg(arguments, 1))?;
    crate::vm::proxy::get_own_property_descriptor_value(realm, &target, &key)
}

fn reflect_define(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "defineProperty")?;
    let key = crate::vm::to_property_key(realm, arg(arguments, 1))?;
    let descriptor = arg(arguments, 2);
    let success = crate::vm::proxy::define_property_value(
        realm,
        &target,
        &key,
        &descriptor,
        false,
    )?;
    Ok(JsValue::Bool(success))
}

fn reflect_get_proto(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "getPrototypeOf")?;
    crate::vm::proxy::get_prototype_of_value(realm, &target)
}

fn reflect_set_proto(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "setPrototypeOf")?;
    let prototype = arg(arguments, 1);
    if !prototype.is_object() && !prototype.is_null() {
        return Err(realm.type_error("Object prototype may only be an Object or null"));
    }
    Ok(JsValue::Bool(crate::vm::proxy::set_prototype_of_value(
        realm, &target, prototype,
    )?))
}

fn reflect_is_extensible(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "isExtensible")?;
    Ok(JsValue::Bool(crate::vm::proxy::is_extensible_value(
        realm, &target,
    )?))
}

fn reflect_prevent_extensions(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    require_target(realm, &target, "preventExtensions")?;
    Ok(JsValue::Bool(crate::vm::proxy::prevent_extensions_value(
        realm, &target,
    )?))
}

fn array_like_items(realm: &mut Realm, value: &JsValue) -> JsResult<Vec<JsValue>> {
    if !value.is_object() {
        return Err(realm.type_error("CreateListFromArrayLike called on non-object"));
    }
    let length = crate::vm::get_value_property(
        realm,
        value,
        &crate::object::PropKey::from("length"),
    )?;
    let length = crate::vm::to_uint32(crate::vm::to_number(realm, length)?) as usize;
    let mut items = Vec::with_capacity(length.min(1024));
    for index in 0..length {
        items.push(crate::vm::get_value_property(
            realm,
            value,
            &crate::object::PropKey::from(index.to_string()),
        )?);
    }
    Ok(items)
}

fn reflect_apply(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    if !target.is_function() {
        return Err(realm.type_error("Reflect.apply target must be callable"));
    }
    let this = arg(arguments, 1);
    let items = array_like_items(realm, &arg(arguments, 2))?;
    crate::vm::call_value(realm, target, this, &items)
}

fn reflect_construct(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let target = arg(arguments, 0);
    if !target.is_function() {
        return Err(realm.type_error("Reflect.construct target must be a constructor"));
    }
    let items = array_like_items(realm, &arg(arguments, 1))?;
    if arguments.len() > 2 && !arg(arguments, 2).is_function() {
        return Err(realm.type_error("Reflect.construct newTarget must be a constructor"));
    }
    crate::vm::construct_value(realm, target, &items)
}
