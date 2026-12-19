//! Minimal `events` module (`EventEmitter`) used by `util.inherits` and
//! stream-like objects.

use crate::object::ObjRef;
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;

const ONCE_FIELD: &str = "__once_callback";
const EVENT_PREFIX: &str = "\0llrt_ev:";

fn class_prototype(realm: &Realm) -> Option<ObjRef> {
    let cell = realm.global_get("\0events_module");
    let cell = cell.as_object()?;
    let constructor = cell.get("EventEmitter");
    let constructor = constructor.as_object()?;
    match constructor.get("prototype") {
        JsValue::Object(prototype) => Some(prototype),
        _ => None,
    }
}

fn constructor(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    if let Some(object) = shared::hidden_object(this)
        && !object.borrow().is_function()
    {
        return Ok(JsValue::Object(object));
    }
    let object = realm.object();
    if let Some(prototype) = class_prototype(realm) {
        object.borrow_mut().set_proto(Some(prototype));
    }
    Ok(JsValue::Object(object))
}

fn on(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    let event = shared::string_argument(realm, arguments, 0)?;
    let callback = crate::builtins::arg(arguments, 1);
    shared::add_listener(realm, &object, &event, callback)?;
    Ok(this.clone())
}

fn once(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    let event = shared::string_argument(realm, arguments, 0)?;
    let callback = crate::builtins::arg(arguments, 1);
    if !callback.is_function() {
        return Err(realm.type_error("listener must be a function"));
    }
    let wrapper = realm.native_function("onceWrapper", 0, |_realm, _this, _arguments| {
        Ok(JsValue::Undefined)
    });
    if let JsValue::Object(wrapper_object) = &wrapper {
        shared::set_hidden(wrapper_object, ONCE_FIELD, callback);
    }
    shared::add_listener(realm, &object, &event, wrapper)?;
    Ok(this.clone())
}

fn off(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    let event = shared::string_argument(realm, arguments, 0)?;
    let callback = crate::builtins::arg(arguments, 1);
    shared::remove_event_listener(realm, &object, &event, &callback)?;
    Ok(this.clone())
}

fn remove_all_listeners(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    match arguments.first() {
        Some(value) if !value.is_undefined() => {
            let event = crate::vm::to_string(realm, value.clone())?;
            let array = realm.array(Vec::new());
            shared::set_hidden(&object, &shared::event_key(&event), JsValue::Object(array));
        }
        _ => {
            let keys: Vec<String> = object
                .borrow()
                .own_keys()
                .into_iter()
                .filter_map(|key| key.to_rc_string().map(|text| text.to_string()))
                .collect();
            for key in keys {
                if key.starts_with(EVENT_PREFIX) {
                    let array = realm.array(Vec::new());
                    object
                        .borrow_mut()
                        .define(key.as_str(), crate::object::Property::hidden(JsValue::Object(array)));
                }
            }
        }
    }
    Ok(this.clone())
}

fn emit(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    let event = shared::string_argument(realm, arguments, 0)?;
    let rest = arguments.get(1..).unwrap_or(&[]);
    let listeners = shared::listeners_for(&object, &event);
    if listeners.is_empty() {
        return Ok(JsValue::Bool(false));
    }
    let mut remaining = Vec::new();
    let mut callbacks = Vec::with_capacity(listeners.len());
    for listener in listeners {
        if let JsValue::Object(wrapper) = &listener
            && let Some(callback) = shared::get_hidden(wrapper, ONCE_FIELD)
        {
            callbacks.push(callback);
            continue;
        }
        remaining.push(listener.clone());
        callbacks.push(listener);
    }
    let array = realm.array(remaining);
    shared::set_hidden(&object, &shared::event_key(&event), JsValue::Object(array));
    let target = JsValue::Object(object);
    for callback in callbacks {
        crate::vm::call_value(realm, callback, target.clone(), rest)?;
    }
    Ok(JsValue::Bool(true))
}

fn listener_count(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    let event = shared::string_argument(realm, arguments, 0)?;
    Ok(JsValue::number(
        shared::listeners_for(&object, &event).len() as f64,
    ))
}

fn event_names(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "EventEmitter")?;
    let keys: Vec<String> = object
        .borrow()
        .own_keys()
        .into_iter()
        .filter_map(|key| key.to_rc_string().map(|text| text.to_string()))
        .collect();
    let mut names = Vec::new();
    for key in keys {
        if let Some(event) = key.strip_prefix(EVENT_PREFIX)
            && !shared::listeners_for(&object, event).is_empty()
        {
            names.push(JsValue::string(event));
        }
    }
    Ok(JsValue::Object(realm.array(names)))
}

fn set_max_listeners(
    _realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    Ok(this.clone())
}

fn static_listener_count(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let JsValue::Object(object) = crate::builtins::arg(arguments, 0) else {
        return Err(realm.type_error("The emitter argument must be an EventEmitter"));
    };
    let event = shared::string_argument(realm, arguments, 1)?;
    Ok(JsValue::number(
        shared::listeners_for(&object, &event).len() as f64,
    ))
}

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let (constructor, prototype) = shared::make_class(realm, "EventEmitter", 0, constructor);
    shared::set_method(realm, &prototype, "on", 2, on);
    shared::set_method(realm, &prototype, "addListener", 2, on);
    shared::set_method(realm, &prototype, "once", 2, once);
    shared::set_method(realm, &prototype, "off", 2, off);
    shared::set_method(realm, &prototype, "removeListener", 2, off);
    shared::set_method(
        realm,
        &prototype,
        "removeAllListeners",
        1,
        remove_all_listeners,
    );
    shared::set_method(realm, &prototype, "emit", 1, emit);
    shared::set_method(realm, &prototype, "listenerCount", 1, listener_count);
    shared::set_method(realm, &prototype, "eventNames", 0, event_names);
    shared::set_method(realm, &prototype, "setMaxListeners", 1, set_max_listeners);
    shared::define_to_string_tag(realm, &prototype, "EventEmitter");
    if let JsValue::Object(constructor_object) = &constructor {
        shared::set_method(
            realm,
            constructor_object,
            "listenerCount",
            2,
            static_listener_count,
        );
    }
    let module = realm.object();
    shared::set_property(&module, "EventEmitter", constructor.clone());
    shared::set_property(&module, "default", constructor.clone());
    let cell = realm.object();
    shared::set_property(&cell, "EventEmitter", constructor);
    let global = realm.global.clone();
    shared::set_property(&global, "\0events_module", JsValue::Object(cell));
    JsValue::Object(module)
}
