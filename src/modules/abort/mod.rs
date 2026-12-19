//! `AbortController` and `AbortSignal` globals, following LLRT's `llrt_abort`.

use std::rc::Rc;

use crate::gc::{Gc, GcRefCell};
use crate::object::{NativeData, ObjRef, Property};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;

fn class_prototype(realm: &Realm, name: &str) -> Option<ObjRef> {
    let constructor = realm.global_get(name);
    let object = constructor.as_object()?;
    let prototype = object.get("prototype");
    match prototype {
        JsValue::Object(object) => Some(object),
        _ => None,
    }
}

fn create_signal(realm: &mut Realm) -> ObjRef {
    let signal = realm.object();
    if let Some(prototype) = class_prototype(realm, "AbortSignal") {
        signal.borrow_mut().set_proto(Some(prototype));
    }
    shared::set_hidden(&signal, "signal", JsValue::Bool(true));
    shared::set_hidden(&signal, "aborted", JsValue::Bool(false));
    shared::set_hidden(&signal, "reason", JsValue::Undefined);
    signal
}

fn abort_exception(realm: &mut Realm, name: &str, message: &str, code: i32) -> JsValue {
    let error = realm.error_object("Error", message);
    if let JsValue::Object(object) = &error {
        let mut data = object.borrow_mut();
        data.define("name", Property::data(JsValue::string(name)));
        data.define("message", Property::data(JsValue::string(message)));
        data.define("code", Property::data(JsValue::Int(code)));
    }
    error
}

fn abort_with_reason(
    realm: &mut Realm,
    signal: &ObjRef,
    reason: Option<JsValue>,
) -> JsResult<()> {
    if shared::get_hidden_bool(signal, "aborted") {
        return Ok(());
    }
    let reason = match reason {
        Some(reason) if !reason.is_undefined() => reason,
        _ => abort_exception(
            realm,
            "AbortError",
            "This operation was aborted",
            20,
        ),
    };
    shared::set_hidden(signal, "aborted", JsValue::Bool(true));
    shared::set_hidden(signal, "reason", reason);
    let event = realm.object();
    shared::set_property(&event, "type", JsValue::string("abort"));
    shared::set_property(&event, "target", JsValue::Object(signal.clone()));
    shared::set_property(
        &event,
        "currentTarget",
        JsValue::Object(signal.clone()),
    );
    let event = JsValue::Object(event);
    if let Some(onabort) = shared::get_hidden(signal, "onabort")
        && onabort.is_function()
    {
        crate::vm::call_value(
            realm,
            onabort,
            JsValue::Object(signal.clone()),
            std::slice::from_ref(&event),
        )?;
    }
    shared::emit_event(realm, signal, "abort", std::slice::from_ref(&event))?;
    Ok(())
}

fn abort_signal_constructor(
    realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    Ok(JsValue::Object(create_signal(realm)))
}

fn abort_controller_constructor(
    realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let controller = realm.object();
    if let Some(prototype) = class_prototype(realm, "AbortController") {
        controller.borrow_mut().set_proto(Some(prototype));
    }
    let signal = create_signal(realm);
    shared::set_hidden(&controller, "signal", JsValue::Object(signal));
    Ok(JsValue::Object(controller))
}

fn controller_signal(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortController")?;
    Ok(shared::get_hidden(&object, "signal").unwrap_or(JsValue::Undefined))
}

fn controller_abort(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortController")?;
    let signal = match shared::get_hidden(&object, "signal") {
        Some(JsValue::Object(signal)) => signal,
        _ => return Ok(JsValue::Undefined),
    };
    let reason = match arguments.first() {
        Some(value) if !value.is_undefined() => Some(value.clone()),
        _ => None,
    };
    abort_with_reason(realm, &signal, reason)?;
    Ok(JsValue::Undefined)
}

fn signal_aborted(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortSignal")?;
    Ok(JsValue::Bool(shared::get_hidden_bool(&object, "aborted")))
}

fn signal_reason(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortSignal")?;
    Ok(shared::get_hidden(&object, "reason").unwrap_or(JsValue::Undefined))
}

fn signal_throw_if_aborted(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortSignal")?;
    if shared::get_hidden_bool(&object, "aborted") {
        return Err(
            shared::get_hidden(&object, "reason").unwrap_or_else(|| {
                abort_exception(realm, "AbortError", "This operation was aborted", 20)
            }),
        );
    }
    Ok(JsValue::Undefined)
}

fn signal_set_reason(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortSignal")?;
    let reason = arguments
        .first()
        .cloned()
        .unwrap_or(JsValue::Undefined);
    shared::set_hidden(&object, "reason", reason);
    Ok(JsValue::Undefined)
}

fn signal_onabort(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortSignal")?;
    Ok(shared::get_hidden(&object, "onabort").unwrap_or(JsValue::Undefined))
}

fn signal_set_onabort(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortSignal")?;
    let listener = arguments
        .first()
        .cloned()
        .unwrap_or(JsValue::Undefined);
    shared::set_hidden(&object, "onabort", listener);
    Ok(JsValue::Undefined)
}

fn signal_add_listener(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortSignal")?;
    let event = crate::builtins::arg(arguments, 0);
    let event = crate::vm::to_string(realm, event)?;
    if event != "abort" {
        return Ok(JsValue::Undefined);
    }
    let listener = crate::builtins::arg(arguments, 1);
    shared::add_listener(realm, &object, "abort", listener)?;
    Ok(JsValue::Undefined)
}

fn signal_remove_listener(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortSignal")?;
    let event = crate::builtins::arg(arguments, 0);
    let event = crate::vm::to_string(realm, event)?;
    if event != "abort" {
        return Ok(JsValue::Undefined);
    }
    let listener = crate::builtins::arg(arguments, 1);
    shared::remove_event_listener(realm, &object, "abort", &listener)?;
    Ok(JsValue::Undefined)
}

fn signal_dispatch_event(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = shared::require_this(realm, this, "AbortSignal")?;
    let event = crate::builtins::arg(arguments, 0);
    let event_type = if event.is_object() {
        shared::get_property(realm, &event, "type")?
    } else {
        JsValue::Undefined
    };
    if let JsValue::String(text) = event_type
        && text.as_ref() == "abort"
    {
        let emitted = shared::emit_event(realm, &object, "abort", &[event])?;
        return Ok(JsValue::Bool(emitted));
    }
    Ok(JsValue::Bool(false))
}

fn signal_abort(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let signal = create_signal(realm);
    let reason = match arguments.first() {
        Some(value) if !value.is_undefined() => Some(value.clone()),
        _ => None,
    };
    abort_with_reason(realm, &signal, reason)?;
    Ok(JsValue::Object(signal))
}

#[cfg(feature = "timers")]
fn timeout_callback(
    realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    if let Some(JsValue::Object(signal)) = data.first() {
        let reason = abort_exception(
            realm,
            "TimeoutError",
            "The operation was aborted due to timeout",
            23,
        );
        abort_with_reason(realm, signal, Some(reason))?;
    }
    Ok(JsValue::Undefined)
}

fn signal_timeout(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let milliseconds = crate::vm::to_number(
        realm,
        crate::builtins::arg(arguments, 0),
    )?;
    let signal = create_signal(realm);
    #[cfg(feature = "timers")]
    {
        let data: NativeData =
            Gc::new(GcRefCell::new(vec![JsValue::Object(signal.clone())]));
        let callback = realm.native_function_data("", 0, data, timeout_callback);
        crate::modules::timers::schedule_value(
            realm,
            callback,
            milliseconds.max(0.0),
            false,
            Vec::new(),
        )?;
    }
    #[cfg(not(feature = "timers"))]
    {
        let _ = milliseconds;
        let reason = abort_exception(
            realm,
            "TimeoutError",
            "The operation was aborted due to timeout",
            23,
        );
        abort_with_reason(realm, &signal, Some(reason))?;
    }
    Ok(JsValue::Object(signal))
}

fn any_listener(
    realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    let Some(JsValue::Object(result)) = data.first() else {
        return Ok(JsValue::Undefined);
    };
    if shared::get_hidden_bool(result, "aborted") {
        return Ok(JsValue::Undefined);
    }
    let source = data.get(1);
    let reason = match source {
        Some(JsValue::Object(source)) => shared::get_hidden(source, "reason"),
        _ => None,
    };
    abort_with_reason(realm, result, reason)?;
    Ok(JsValue::Undefined)
}

fn signal_any(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let items = crate::vm::iterable_items(realm, crate::builtins::arg(arguments, 0))?;
    let result = create_signal(realm);
    let mut sources = Vec::with_capacity(items.len());
    for item in items {
        let JsValue::Object(signal) = item else {
            return Err(realm.type_error("Value is not an AbortSignal instance"));
        };
        if shared::get_hidden(&signal, "signal").is_none() {
            return Err(realm.type_error("Value is not an AbortSignal instance"));
        }
        if shared::get_hidden_bool(&signal, "aborted") {
            let reason = shared::get_hidden(&signal, "reason");
            shared::set_hidden(&result, "aborted", JsValue::Bool(true));
            if let Some(reason) = reason {
                shared::set_hidden(&result, "reason", reason);
            }
            return Ok(JsValue::Object(result));
        }
        sources.push(signal);
    }
    for source in sources {
        let data: NativeData = Gc::new(GcRefCell::new(vec![
            JsValue::Object(result.clone()),
            JsValue::Object(source.clone()),
        ]));
        let callback = realm.native_function_data("", 0, data, any_listener);
        shared::add_listener(realm, &source, "abort", callback)?;
    }
    Ok(JsValue::Object(result))
}

pub(crate) fn install(realm: &mut Realm) {
    let (_controller_ctor, controller_proto) = shared::install_global_class(
        realm,
        "AbortController",
        0,
        abort_controller_constructor,
    );
    shared::define_getter(
        realm,
        &controller_proto,
        "signal",
        controller_signal,
    );
    shared::set_method(realm, &controller_proto, "abort", 1, controller_abort);
    shared::define_to_string_tag(realm, &controller_proto, "AbortController");

    let (signal_ctor, signal_proto) = shared::install_global_class(
        realm,
        "AbortSignal",
        0,
        abort_signal_constructor,
    );
    shared::define_getter(realm, &signal_proto, "aborted", signal_aborted);
    shared::define_accessor(
        realm,
        &signal_proto,
        "reason",
        signal_reason,
        Some(Rc::new(|realm, this, arguments| {
            let _ = signal_set_reason(realm, this, arguments)?;
            Ok(JsValue::Undefined)
        })),
    );
    shared::define_accessor(
        realm,
        &signal_proto,
        "onabort",
        signal_onabort,
        Some(Rc::new(|realm, this, arguments| {
            let _ = signal_set_onabort(realm, this, arguments)?;
            Ok(JsValue::Undefined)
        })),
    );
    shared::set_method(
        realm,
        &signal_proto,
        "addEventListener",
        2,
        signal_add_listener,
    );
    shared::set_method(
        realm,
        &signal_proto,
        "removeEventListener",
        2,
        signal_remove_listener,
    );
    shared::set_method(
        realm,
        &signal_proto,
        "dispatchEvent",
        1,
        signal_dispatch_event,
    );
    shared::set_method(
        realm,
        &signal_proto,
        "throwIfAborted",
        0,
        signal_throw_if_aborted,
    );
    shared::define_to_string_tag(realm, &signal_proto, "AbortSignal");

    shared::set_method(realm, &signal_ctor, "abort", 1, signal_abort);
    shared::set_method(realm, &signal_ctor, "timeout", 1, signal_timeout);
    shared::set_method(realm, &signal_ctor, "any", 1, signal_any);
}

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let module = realm.object();
    shared::set_property(
        &module,
        "AbortController",
        realm.global_get("AbortController"),
    );
    shared::set_property(
        &module,
        "AbortSignal",
        realm.global_get("AbortSignal"),
    );
    JsValue::Object(module)
}
