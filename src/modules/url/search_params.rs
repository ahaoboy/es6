//! `URLSearchParams` implementation.

use crate::object::ObjRef;
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;
use crate::modules::shared::text;

pub(crate) const FIELD_PAIRS: &str = "usp_pairs";
pub(crate) const FIELD_PARENT: &str = "usp_parent";

fn class_prototype(realm: &Realm) -> Option<ObjRef> {
    let constructor = realm.global_get("URLSearchParams");
    let object = constructor.as_object()?;
    match object.get("prototype") {
        JsValue::Object(prototype) => Some(prototype),
        _ => None,
    }
}

pub(crate) fn parse_query(query: &str) -> Vec<(String, String)> {
    let query = query.strip_prefix('?').unwrap_or(query);
    if query.is_empty() {
        return Vec::new();
    }
    query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (key, value) = match part.split_once('=') {
                Some((key, value)) => (key, value),
                None => (part, ""),
            };
            (
                text::percent_decode(key, true),
                text::percent_decode(value, true),
            )
        })
        .collect()
}

pub(crate) fn encode_pairs(pairs: &[(String, String)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| {
            format!(
                "{}={}",
                text::form_url_encode(key),
                text::form_url_encode(value)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

pub(crate) fn read_pairs(object: &ObjRef) -> Vec<(String, String)> {
    let Some(JsValue::Object(array)) = shared::get_hidden(object, FIELD_PAIRS) else {
        return Vec::new();
    };
    let items = array.borrow().array_items().unwrap_or_default();
    let mut pairs = Vec::with_capacity(items.len());
    for item in items {
        let JsValue::Object(pair) = item else {
            continue;
        };
        let values = pair.borrow().array_items().unwrap_or_default();
        let key = values
            .first()
            .and_then(|value| value.as_string())
            .map(|value| value.to_string())
            .unwrap_or_default();
        let value = values
            .get(1)
            .and_then(|value| value.as_string())
            .map(|value| value.to_string())
            .unwrap_or_default();
        pairs.push((key, value));
    }
    pairs
}

pub(crate) fn write_pairs(realm: &mut Realm, object: &ObjRef, pairs: Vec<(String, String)>) {
    let array = pairs_to_array(realm, &pairs);
    shared::set_hidden(object, FIELD_PAIRS, JsValue::Object(array));
    sync_parent(realm, object, &pairs);
}

pub(crate) fn write_pairs_no_sync(
    realm: &mut Realm,
    object: &ObjRef,
    pairs: &[(String, String)],
) {
    let array = pairs_to_array(realm, pairs);
    shared::set_hidden(object, FIELD_PAIRS, JsValue::Object(array));
}

fn pairs_to_array(realm: &mut Realm, pairs: &[(String, String)]) -> ObjRef {
    let items = pairs
        .iter()
        .map(|(key, value)| {
            JsValue::Object(realm.array(vec![
                JsValue::string(key.clone()),
                JsValue::string(value.clone()),
            ]))
        })
        .collect();
    realm.array(items)
}

fn sync_parent(realm: &mut Realm, object: &ObjRef, pairs: &[(String, String)]) {
    let Some(JsValue::Object(parent)) = shared::get_hidden(object, FIELD_PARENT) else {
        return;
    };
    let encoded = encode_pairs(pairs);
    let search = if encoded.is_empty() {
        String::new()
    } else {
        format!("?{encoded}")
    };
    super::url_class::set_url_search(realm, &parent, search);
}

pub(crate) fn reset_from_search(realm: &mut Realm, object: &ObjRef, search: &str) {
    let pairs = parse_query(search);
    write_pairs_no_sync(realm, object, &pairs);
}

pub(crate) fn set_parent(object: &ObjRef, parent: &ObjRef) {
    shared::set_hidden(object, FIELD_PARENT, JsValue::Object(parent.clone()));
}

pub(crate) fn create(realm: &mut Realm, query: &str) -> ObjRef {
    let object = realm.object();
    if let Some(prototype) = class_prototype(realm) {
        object.borrow_mut().set_proto(Some(prototype));
    }
    let pairs = parse_query(query);
    write_pairs_no_sync(realm, &object, &pairs);
    object
}

fn required_string(realm: &mut Realm, value: JsValue, name: &str) -> JsResult<String> {
    if value.is_undefined() {
        return Err(realm.type_error(format!("{name} is required")));
    }
    crate::vm::to_string(realm, value)
}

fn constructor(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let object = match shared::hidden_object(this) {
        Some(object) if !object.borrow().is_function() => object,
        _ => realm.object(),
    };
    if let Some(prototype) = class_prototype(realm) {
        object.borrow_mut().set_proto(Some(prototype));
    }
    let init = crate::builtins::arg(arguments, 0);
    let pairs = if init.is_undefined() {
        Vec::new()
    } else if let JsValue::String(text_value) = &init {
        parse_query(text_value.as_str())
    } else if let Some(init_object) = init.as_object().map(|object| object.to_ref()) {
        if shared::get_hidden(&init_object, FIELD_PAIRS).is_some() {
            read_pairs(&init_object)
        } else {
            let iterator_symbol = realm.well_known_symbol("iterator");
            let iterator_method = crate::vm::get_value_property(
                realm,
                &init,
                &crate::object::PropKey::Symbol(iterator_symbol),
            )?;
            if iterator_method.is_function() {
                let items = crate::vm::iterable_items(realm, init.clone())?;
                let mut pairs = Vec::new();
                for item in items {
                    let values = crate::vm::iterable_items(realm, item)?;
                    let key = values.first().cloned().unwrap_or(JsValue::Undefined);
                    let value = values.get(1).cloned().unwrap_or(JsValue::Undefined);
                    pairs.push((
                        crate::vm::to_string(realm, key)?,
                        crate::vm::to_string(realm, value)?,
                    ));
                }
                pairs
            } else {
                let keys = crate::vm::proxy::enumerable_own_keys_value(realm, &init)?;
                let mut pairs = Vec::new();
                for key in keys {
                    let name = match &key {
                        crate::object::PropKey::Str(text) => text.to_string(),
                        crate::object::PropKey::Index(index) => index.to_string(),
                        crate::object::PropKey::Symbol(_) => continue,
                    };
                    let value = crate::vm::get_value_property(realm, &init, &key)?;
                    pairs.push((name, crate::vm::to_string(realm, value)?));
                }
                pairs
            }
        }
    } else {
        // Any other iterable (for example an iterator).
        let items = crate::vm::iterable_items(realm, init)?;
        let mut pairs = Vec::new();
        for item in items {
            let values = crate::vm::iterable_items(realm, item)?;
            let key = values
                .first()
                .cloned()
                .unwrap_or(JsValue::Undefined);
            let value = values
                .get(1)
                .cloned()
                .unwrap_or(JsValue::Undefined);
            pairs.push((
                crate::vm::to_string(realm, key)?,
                crate::vm::to_string(realm, value)?,
            ));
        }
        pairs
    };
    write_pairs_no_sync(realm, &object, &pairs);
    Ok(JsValue::Object(object))
}

fn this_object(realm: &Realm, this: &JsValue) -> JsResult<ObjRef> {
    shared::require_this(realm, this, "URLSearchParams")
}

fn get_size(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    Ok(JsValue::number(read_pairs(&object).len() as f64))
}

fn append(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let key = required_string(realm, crate::builtins::arg(arguments, 0), "key")?;
    let value = required_string(realm, crate::builtins::arg(arguments, 1), "value")?;
    let mut pairs = read_pairs(&object);
    pairs.push((key, value));
    write_pairs(realm, &object, pairs);
    Ok(JsValue::Undefined)
}

fn delete(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let key = required_string(realm, crate::builtins::arg(arguments, 0), "key")?;
    let value = arguments.get(1).filter(|value| !value.is_undefined()).cloned();
    let value = match value {
        Some(value) => Some(crate::vm::to_string(realm, value)?),
        None => None,
    };
    let pairs = read_pairs(&object);
    let filtered = pairs
        .into_iter()
        .filter(|(k, v)| {
            if k != &key {
                return true;
            }
            if let Some(value) = &value {
                v != value
            } else {
                false
            }
        })
        .collect();
    write_pairs(realm, &object, filtered);
    Ok(JsValue::Undefined)
}

fn get(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let key = required_string(realm, crate::builtins::arg(arguments, 0), "key")?;
    Ok(read_pairs(&object)
        .into_iter()
        .find(|(k, _)| k == &key)
        .map(|(_, value)| JsValue::string(value))
        .unwrap_or(JsValue::Null))
}

fn get_all(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let key = required_string(realm, crate::builtins::arg(arguments, 0), "key")?;
    let values = read_pairs(&object)
        .into_iter()
        .filter(|(k, _)| k == &key)
        .map(|(_, value)| JsValue::string(value))
        .collect();
    Ok(JsValue::Object(realm.array(values)))
}

fn has(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let key = required_string(realm, crate::builtins::arg(arguments, 0), "key")?;
    let value = match arguments.get(1).filter(|value| !value.is_undefined()) {
        Some(value) => Some(crate::vm::to_string(realm, value.clone())?),
        None => None,
    };
    let found = read_pairs(&object).into_iter().any(|(k, v)| {
        k == key && value.as_ref().is_none_or(|expected| expected == &v)
    });
    Ok(JsValue::Bool(found))
}

fn set(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let key = required_string(realm, crate::builtins::arg(arguments, 0), "key")?;
    let value = required_string(realm, crate::builtins::arg(arguments, 1), "value")?;
    let pairs = read_pairs(&object);
    let mut result = Vec::with_capacity(pairs.len() + 1);
    let mut replaced = false;
    for (k, v) in pairs {
        if k == key {
            if !replaced {
                result.push((key.clone(), value.clone()));
                replaced = true;
            }
        } else {
            result.push((k, v));
        }
    }
    if !replaced {
        result.push((key, value));
    }
    write_pairs(realm, &object, result);
    Ok(JsValue::Undefined)
}

fn sort(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let mut pairs = read_pairs(&object);
    pairs.sort_by(|(a_key, a_value), (b_key, b_value)| {
        crate::coerce::utf16_cmp(a_key, b_key)
            .then_with(|| crate::coerce::utf16_cmp(a_value, b_value))
    });
    write_pairs(realm, &object, pairs);
    Ok(JsValue::Undefined)
}

fn to_string(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    Ok(JsValue::string(encode_pairs(&read_pairs(&object))))
}

fn keys(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let values = read_pairs(&object)
        .into_iter()
        .map(|(key, _)| JsValue::string(key))
        .collect();
    Ok(JsValue::Object(realm.iterator(values)))
}

fn values(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let values = read_pairs(&object)
        .into_iter()
        .map(|(_, value)| JsValue::string(value))
        .collect();
    Ok(JsValue::Object(realm.iterator(values)))
}

fn entries(realm: &mut Realm, this: &JsValue, _arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let values = read_pairs(&object)
        .into_iter()
        .map(|(key, value)| {
            JsValue::Object(realm.array(vec![
                JsValue::string(key),
                JsValue::string(value),
            ]))
        })
        .collect();
    Ok(JsValue::Object(realm.iterator(values)))
}

fn for_each(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let object = this_object(realm, this)?;
    let callback = crate::builtins::arg(arguments, 0);
    if !callback.is_function() {
        return Err(realm.type_error("callback must be a function"));
    }
    let this_arg = crate::builtins::arg(arguments, 1);
    let mut index = 0;
    loop {
        let pairs = read_pairs(&object);
        let Some((key, value)) = pairs.get(index).cloned() else {
            break;
        };
        crate::vm::call_value(
            realm,
            callback.clone(),
            this_arg.clone(),
            &[
                JsValue::string(value),
                JsValue::string(key),
                this.clone(),
            ],
        )?;
        index += 1;
    }
    Ok(JsValue::Undefined)
}

pub(crate) fn install(realm: &mut Realm) {
    let (_constructor, prototype) =
        shared::install_global_class(realm, "URLSearchParams", 1, constructor);
    shared::define_getter(realm, &prototype, "size", get_size);
    shared::define_to_string_tag(realm, &prototype, "URLSearchParams");
    shared::set_method(realm, &prototype, "append", 2, append);
    shared::set_method(realm, &prototype, "delete", 1, delete);
    shared::set_method(realm, &prototype, "get", 1, get);
    shared::set_method(realm, &prototype, "getAll", 1, get_all);
    shared::set_method(realm, &prototype, "has", 1, has);
    shared::set_method(realm, &prototype, "set", 2, set);
    shared::set_method(realm, &prototype, "sort", 0, sort);
    shared::set_method(realm, &prototype, "toString", 0, to_string);
    shared::set_method(realm, &prototype, "keys", 0, keys);
    shared::set_method(realm, &prototype, "values", 0, values);
    shared::set_method(realm, &prototype, "entries", 0, entries);
    shared::set_method(realm, &prototype, "forEach", 1, for_each);
    let iterator = realm.well_known_symbol("iterator");
    shared::set_method_symbol(
        realm,
        &prototype,
        iterator,
        "[Symbol.iterator]",
        0,
        entries,
    );
}
