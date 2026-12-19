//! `util` module: formatting, inheritance helpers, styleText and Web text
//! encoding classes.

mod style_text;
mod text_decoder;
mod text_encoder;

use crate::object::Property;
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;

pub(crate) fn install(realm: &mut Realm) {
    let (encoder_ctor, encoder_proto) =
        shared::install_global_class(realm, "TextEncoder", 0, text_encoder::constructor);
    text_encoder::install(realm, encoder_ctor, encoder_proto);

    let (decoder_ctor, decoder_proto) =
        shared::install_global_class(realm, "TextDecoder", 0, text_decoder::constructor);
    text_decoder::install(realm, decoder_ctor, decoder_proto);

    install_stream_classes(realm);
}

fn resolved_promise(realm: &mut Realm, value: JsValue) -> JsResult<JsValue> {
    let promise = realm.promise();
    crate::promise::resolve(realm, &promise, value)?;
    Ok(JsValue::Object(promise))
}

fn stream_object(realm: &mut Realm, controller: &crate::object::ObjRef, kind: &str) -> JsValue {
    let stream = realm.object();
    shared::set_hidden(&stream, "controller", JsValue::Object(controller.clone()));
    shared::set_hidden(&stream, "stream_kind", JsValue::string(kind));
    if kind == "readable" {
        shared::set_method(realm, &stream, "getReader", 0, |realm, this, _| {
            let stream = shared::require_this(realm, this, "ReadableStream")?;
            let reader = realm.object();
            shared::set_hidden(
                &reader,
                "controller",
                shared::get_hidden(&stream, "controller").unwrap_or(JsValue::Undefined),
            );
            shared::set_hidden(&reader, "stream_kind", JsValue::string("reader"));
            shared::set_method(realm, &reader, "read", 0, stream_reader_read);
            shared::set_method(realm, &reader, "releaseLock", 0, |_, _, _| Ok(JsValue::Undefined));
            Ok(JsValue::Object(reader))
        });
    } else {
        shared::set_method(realm, &stream, "getWriter", 0, |realm, this, _| {
            let stream = shared::require_this(realm, this, "WritableStream")?;
            let writer = realm.object();
            shared::set_hidden(
                &writer,
                "controller",
                shared::get_hidden(&stream, "controller").unwrap_or(JsValue::Undefined),
            );
            shared::set_hidden(&writer, "stream_kind", JsValue::string("writer"));
            shared::set_method(realm, &writer, "write", 1, stream_writer_write);
            shared::set_method(realm, &writer, "close", 0, stream_writer_close);
            Ok(JsValue::Object(writer))
        });
    }
    JsValue::Object(stream)
}

fn stream_chunks(controller: &crate::object::ObjRef) -> Vec<JsValue> {
    match shared::get_hidden(controller, "stream_chunks") {
        Some(JsValue::Object(array)) => array.borrow().array_items().unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn set_stream_chunks(realm: &mut Realm, controller: &crate::object::ObjRef, chunks: Vec<JsValue>) {
    let array = realm.array(chunks);
    shared::set_hidden(controller, "stream_chunks", JsValue::Object(array));
}

fn push_stream_chunk(realm: &mut Realm, controller: &crate::object::ObjRef, value: JsValue) {
    let mut chunks = stream_chunks(controller);
    chunks.push(value);
    set_stream_chunks(realm, controller, chunks);
}

fn stream_reader_read(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let reader = shared::require_this(realm, this, "ReadableStreamDefaultReader")?;
    let Some(JsValue::Object(controller)) = shared::get_hidden(&reader, "controller") else {
        let result = empty_read_result(realm, true);
        return resolved_promise(realm, result);
    };
    let mut chunks = stream_chunks(&controller);
    let (value, done) = if chunks.is_empty() {
        (JsValue::Undefined, shared::get_hidden_bool(&controller, "stream_closed"))
    } else {
        let value = chunks.remove(0);
        set_stream_chunks(realm, &controller, chunks);
        (value, false)
    };
    let result = empty_read_result(realm, done);
    if let JsValue::Object(object) = &result {
        shared::set_property(object, "value", value);
    }
    resolved_promise(realm, result)
}

fn empty_read_result(realm: &mut Realm, done: bool) -> JsValue {
    let result = realm.object();
    shared::set_property(&result, "value", JsValue::Undefined);
    shared::set_property(&result, "done", JsValue::Bool(done));
    JsValue::Object(result)
}

fn stream_writer_write(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let writer = shared::require_this(realm, this, "WritableStreamDefaultWriter")?;
    let Some(JsValue::Object(controller)) = shared::get_hidden(&writer, "controller") else {
        return resolved_promise(realm, JsValue::Undefined);
    };
    let is_decoder = shared::get_hidden_bool(&controller, "stream_is_decoder");
    if is_decoder {
        let input = crate::builtins::arg(arguments, 0);
        let bytes = shared::bytes_from_value(realm, input)?;
        let chunk = shared::byte_array_value(realm, bytes);
        let options = realm.object();
        shared::set_property(&options, "stream", JsValue::Bool(true));
        let decoder = shared::get_hidden(&controller, "stream_decoder")
            .unwrap_or(JsValue::Undefined);
        let decode = shared::get_property(realm, &decoder, "decode")?;
        let text = crate::vm::call_value(
            realm,
            decode,
            decoder,
            &[chunk, JsValue::Object(options)],
        )?;
        if let JsValue::String(text) = text
            && !text.is_empty()
        {
            push_stream_chunk(realm, &controller, JsValue::String(text));
        }
    } else {
        let value = crate::builtins::arg(arguments, 0);
        let text = match value {
            JsValue::String(text) => text,
            crate::value::JsValue::Undefined => {
                return resolved_promise(realm, JsValue::Undefined);
            }
            _ => return Err(realm.type_error("The chunk must be a string")),
        };
        let bytes = text.as_bytes().to_vec();
        let chunk = shared::byte_array_value(realm, bytes);
        push_stream_chunk(realm, &controller, chunk);
    }
    resolved_promise(realm, JsValue::Undefined)
}

fn stream_writer_close(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let writer = shared::require_this(realm, this, "WritableStreamDefaultWriter")?;
    if let Some(JsValue::Object(controller)) = shared::get_hidden(&writer, "controller") {
        if shared::get_hidden_bool(&controller, "stream_is_decoder") {
            let decoder = shared::get_hidden(&controller, "stream_decoder")
                .unwrap_or(JsValue::Undefined);
            let decode = shared::get_property(realm, &decoder, "decode")?;
            let text = crate::vm::call_value(realm, decode, decoder, &[])?;
            if let JsValue::String(text) = text
                && !text.is_empty()
            {
                push_stream_chunk(realm, &controller, JsValue::String(text));
            }
        }
        shared::set_hidden(&controller, "stream_closed", JsValue::Bool(true));
    }
    resolved_promise(realm, JsValue::Undefined)
}

fn install_stream_classes(realm: &mut Realm) {
    for (name, tag) in [
        ("TextEncoderStream", "TextEncoderStream"),
        ("TextDecoderStream", "TextDecoderStream"),
    ] {
        let is_decoder = name == "TextDecoderStream";
        let (constructor, prototype) =
            shared::install_global_class(realm, name, 0, move |realm, _this, arguments| {
                let object = match shared::hidden_object(_this) {
                    Some(object) if !object.borrow().is_function() => object,
                    _ => realm.object(),
                };
                if let Some(prototype) = shared::get_property(
                    realm,
                    &realm.global_get(name),
                    "prototype",
                )?
                .as_object()
                {
                    object
                        .borrow_mut()
                        .set_proto(Some(prototype.to_ref()));
                }
                let encoding = if is_decoder {
                    let label = match arguments.first() {
                        None | Some(JsValue::Undefined) => "utf-8".to_string(),
                        Some(value) => crate::vm::to_string(realm, value.clone())?,
                    };
                    shared::text::normalize_encoding(&label).ok_or_else(|| {
                        realm.range_error(format!(
                            "The \"{label}\" encoding is not supported"
                        ))
                    })?
                } else {
                    "utf-8"
                };
                let controller = realm.object();
                shared::set_hidden(&controller, "stream_chunks", JsValue::Object(realm.array(Vec::new())));
                shared::set_hidden(&controller, "stream_closed", JsValue::Bool(false));
                shared::set_hidden(&controller, "stream_is_decoder", JsValue::Bool(is_decoder));
                if is_decoder {
                    let options = realm.object();
                    shared::set_property(&options, "ignoreBOM", JsValue::Bool(false));
                    let decoder = crate::vm::construct_value(
                        realm,
                        realm.global_get("TextDecoder"),
                        &[
                            JsValue::string(encoding),
                            JsValue::Object(options),
                        ],
                    )?;
                    shared::set_hidden(
                        &controller,
                        "stream_decoder",
                        decoder,
                    );
                }
                let readable = stream_object(realm, &controller, "readable");
                let writable = stream_object(realm, &controller, "writable");
                shared::set_hidden(&object, "encoding", JsValue::string(encoding));
                shared::set_hidden(&object, "controller", JsValue::Object(controller));
                shared::set_hidden(&object, "readable", readable);
                shared::set_hidden(&object, "writable", writable);
                Ok(JsValue::Object(object))
            });
        let _ = constructor;
        shared::define_to_string_tag(realm, &prototype, tag);
        shared::define_getter(realm, &prototype, "encoding", |realm, this, _| {
            let object = shared::require_this(realm, this, tag)?;
            Ok(shared::get_hidden(&object, "encoding")
                .unwrap_or_else(|| JsValue::string("utf-8")))
        });
        shared::define_getter(realm, &prototype, "readable", |realm, this, _| {
            let object = shared::require_this(realm, this, tag)?;
            Ok(shared::get_hidden(&object, "readable").unwrap_or(JsValue::Undefined))
        });
        shared::define_getter(realm, &prototype, "writable", |realm, this, _| {
            let object = shared::require_this(realm, this, tag)?;
            Ok(shared::get_hidden(&object, "writable").unwrap_or(JsValue::Undefined))
        });
    }
}

fn format(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    Ok(JsValue::string(shared::format::format_values(
        realm, arguments,
    )?))
}

fn inspect(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = crate::builtins::arg(arguments, 0);
    Ok(JsValue::string(shared::format::inspect_value(
        realm, &value, true,
    )?))
}

fn inherits(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let constructor = crate::builtins::arg(arguments, 0);
    let super_constructor = crate::builtins::arg(arguments, 1);
    if !constructor.is_function() || !super_constructor.is_function() {
        return Err(realm.type_error(
            "The \"constructor\" and \"superConstructor\" arguments must be functions",
        ));
    }
    let super_prototype = shared::get_property(realm, &super_constructor, "prototype")?;
    let JsValue::Object(super_prototype) = super_prototype else {
        return Err(realm.type_error("Super constructor has no prototype"));
    };
    let prototype = {
        let existing = shared::get_property(realm, &constructor, "prototype")?;
        match existing {
            JsValue::Object(object) => object,
            _ => {
                let prototype = realm.object();
                shared::set_property_value(
                    realm,
                    &constructor,
                    "prototype",
                    JsValue::Object(prototype.clone()),
                )?;
                prototype
            }
        }
    };
    prototype
        .borrow_mut()
        .set_proto(Some(super_prototype));
    shared::set_property_value(realm, &constructor, "super_", super_constructor)?;
    Ok(JsValue::Undefined)
}

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let module = realm.object();
    shared::set_method(realm, &module, "format", 1, format);
    shared::set_method(realm, &module, "inherits", 2, inherits);
    shared::set_method(realm, &module, "styleText", 2, style_text::style_text);
    let inspect_fn = realm.native_function("inspect", 2, inspect);
    let inspect_symbol = realm.well_known_symbol("nodejs.util.inspect.custom");
    if let JsValue::Object(object) = &inspect_fn {
        object
            .borrow_mut()
            .define("custom", Property::data(JsValue::Symbol(inspect_symbol)));
    }
    shared::set_property(&module, "inspect", inspect_fn);
    for name in [
        "TextEncoder",
        "TextDecoder",
        "TextEncoderStream",
        "TextDecoderStream",
    ] {
        shared::set_property(&module, name, realm.global_get(name));
    }
    JsValue::Object(module)
}
