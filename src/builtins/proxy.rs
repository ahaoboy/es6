use super::*;
use crate::gc::{Gc, GcRefCell};
use crate::object::NativeData;
use crate::value::JsValue;

// QuickJS: JS_NewProxy / js_proxy_constructor (quickjs.c).
pub fn install(realm: &mut Realm) {
    let constructor = realm.native_function("Proxy", 2, constructor);
    let target = constructor.as_object().unwrap().to_ref();
    define_method(realm, &target, "revocable", 2, revocable);
    let global = realm.global.clone();
    define_value(&global, "Proxy", constructor);
}

fn constructor(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    if !this.is_object() || this.is_function() {
        return Err(realm.type_error("Constructor Proxy requires 'new'"));
    }
    let target = match arg(arguments, 0) {
        JsValue::Object(object) => object,
        _ => return Err(realm.type_error("Proxy target must be an object")),
    };
    let handler = match arg(arguments, 1) {
        JsValue::Object(object) => object,
        _ => return Err(realm.type_error("Proxy handler must be an object")),
    };
    Ok(JsValue::Object(realm.proxy(target, handler)))
}

fn revocable(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let target = match arg(arguments, 0) {
        JsValue::Object(object) => object,
        _ => return Err(realm.type_error("Proxy target must be an object")),
    };
    let handler = match arg(arguments, 1) {
        JsValue::Object(object) => object,
        _ => return Err(realm.type_error("Proxy handler must be an object")),
    };
    let proxy = realm.proxy(target, handler);
    let data: NativeData = Gc::new(GcRefCell::new(vec![JsValue::Object(proxy.clone())]));
    let revoke = realm.native_function_data("revoke", 0, data, revoke_proxy);
    let result = realm.object();
    {
        let mut result_data = result.borrow_mut();
        result_data.define("proxy", Property::data(JsValue::Object(proxy)));
        result_data.define("revoke", Property::data(revoke));
    }
    Ok(JsValue::Object(result))
}

fn revoke_proxy(
    realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    if let Some(JsValue::Object(proxy)) = data.first() {
        crate::vm::proxy::revoke_proxy(realm, proxy)?;
    }
    Ok(JsValue::Undefined)
}
