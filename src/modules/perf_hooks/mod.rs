//! `perf_hooks` module and the global `performance` object.

use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::object::Object;
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;

fn start() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

fn time_origin() -> f64 {
    static ORIGIN: OnceLock<f64> = OnceLock::new();
    *ORIGIN.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64() * 1000.0)
            .unwrap_or(0.0)
    })
}

fn now() -> f64 {
    start().elapsed().as_secs_f64() * 1000.0
}

fn performance_now(
    _realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    Ok(JsValue::number(now()))
}

fn performance_to_json(
    realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = realm.object();
    shared::set_property(&object, "timeOrigin", JsValue::number(time_origin()));
    Ok(JsValue::Object(object))
}

fn performance_time_origin(
    _realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    Ok(JsValue::number(time_origin()))
}

pub(crate) fn install(realm: &mut Realm) {
    let performance = realm.object();
    shared::set_method(realm, &performance, "now", 0, performance_now);
    shared::set_method(realm, &performance, "toJSON", 0, performance_to_json);
    shared::define_getter(realm, &performance, "timeOrigin", performance_time_origin);
    shared::define_to_string_tag(realm, &performance, "Performance");
    let global = realm.global.clone();
    Object::from_ref(global).set("performance", JsValue::Object(performance));
}

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let module = realm.object();
    shared::set_property(
        &module,
        "performance",
        realm.global_get("performance"),
    );
    JsValue::Object(module)
}
