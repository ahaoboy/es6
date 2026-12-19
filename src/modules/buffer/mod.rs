//! Node-style `Buffer` built on the engine's `Uint8Array`, plus `Blob`/`File`.

mod blob;

use crate::object::{ByteBuffer, ObjRef, ObjectKind, PropKey, Property, TypedArrayData, TypedArrayKind};
use crate::runtime::Realm;
use crate::value::{JsResult, JsValue};

use crate::modules::shared;
use crate::modules::shared::text;

const MAX_BUFFER_SIZE: usize = 1 << 30;

fn buffer_prototype(realm: &Realm) -> Option<ObjRef> {
    let constructor = realm.global_get("Buffer");
    let object = constructor.as_object()?;
    match object.get("prototype") {
        JsValue::Object(prototype) => Some(prototype),
        _ => None,
    }
}

fn from_shared(
    realm: &mut Realm,
    buffer: ObjRef,
    bytes: ByteBuffer,
    byte_offset: usize,
    length: usize,
) -> JsValue {
    let array = realm.typed_array(TypedArrayData {
        kind: TypedArrayKind::Uint8,
        buffer,
        bytes,
        byte_offset,
        length,
    });
    if let Some(prototype) = buffer_prototype(realm) {
        array.borrow_mut().set_proto(Some(prototype));
    }
    JsValue::Object(array)
}

fn from_new_bytes(realm: &mut Realm, bytes: Vec<u8>) -> JsValue {
    let length = bytes.len();
    let buffer = realm.array_buffer_from(bytes);
    let bytes = match &buffer.borrow().kind {
        ObjectKind::ArrayBuffer(data) => data.bytes.clone(),
        _ => unreachable!(),
    };
    from_shared(realm, buffer, bytes, 0, length)
}

#[allow(dead_code)]
pub(crate) fn from_bytes(realm: &mut Realm, bytes: Vec<u8>) -> JsValue {
    from_new_bytes(realm, bytes)
}

pub(crate) fn is_buffer(realm: &Realm, value: &JsValue) -> bool {
    let Some(prototype) = buffer_prototype(realm) else {
        return false;
    };
    let JsValue::Object(object) = value else {
        return false;
    };
    let data = object.borrow();
    let Some(mut current) = data.prototype.clone() else {
        return false;
    };
    loop {
        if crate::gc::Gc::ptr_eq(&current, &prototype) {
            return true;
        }
        let next = current.borrow().prototype.clone();
        match next {
            Some(next) => current = next,
            None => return false,
        }
    }
}

fn encoding_at(realm: &mut Realm, arguments: &[JsValue], index: usize) -> JsResult<&'static str> {
    match arguments.get(index) {
        None | Some(JsValue::Undefined) | Some(JsValue::Null) => Ok("utf-8"),
        Some(JsValue::String(text_value)) => {
            let original = text_value.to_string();
            text::normalize_node_encoding(&original)
                .ok_or_else(|| realm.type_error(format!("Unknown encoding: {original}")))
        }
        Some(value) => {
            let original = crate::vm::to_string(realm, value.clone())?;
            text::normalize_node_encoding(&original)
                .ok_or_else(|| realm.type_error(format!("Unknown encoding: {original}")))
        }
    }
}

fn buffer_data(realm: &Realm, this: &JsValue) -> JsResult<TypedArrayData> {
    if let JsValue::Object(object) = this {
        let data = object.borrow();
        if let ObjectKind::TypedArray(array) = &data.kind {
            return Ok((**array).clone());
        }
    }
    Err(realm.type_error("This is not a Buffer"))
}

fn parse_size(realm: &mut Realm, value: JsValue) -> JsResult<usize> {
    let number = crate::vm::to_number(realm, value)?;
    if number.is_nan() || number < 0.0 {
        return Err(realm.type_error(
            "The value of \"size\" is out of range. It must be >= 0",
        ));
    }
    if !number.is_finite() || number > MAX_BUFFER_SIZE as f64 {
        return Err(realm.range_error(
            "The value of \"size\" is out of range. It must be <= 1073741824",
        ));
    }
    Ok(number as usize)
}

fn allocate_buffer(
    realm: &mut Realm,
    size: usize,
    fill: Option<&JsValue>,
    encoding: &'static str,
) -> JsResult<JsValue> {
    if size > MAX_BUFFER_SIZE {
        return Err(realm.range_error(
            "The value of \"size\" is out of range. It must be <= 1073741824",
        ));
    }
    let mut bytes = vec![0u8; size];
    if let Some(fill) = fill {
        match fill {
            JsValue::Undefined | JsValue::Null | JsValue::Bool(_) => {}
            JsValue::Int(value) => {
                bytes.fill((*value as u32 & 0xFF) as u8);
            }
            JsValue::Float(value) => {
                bytes.fill((*value as u32 & 0xFF) as u8);
            }
            JsValue::String(text_value) => {
                let pattern = text::encode_string(text_value.as_str(), encoding)
                    .map_err(|message| realm.type_error(message))?;
                if !pattern.is_empty() {
                    for (index, byte) in bytes.iter_mut().enumerate() {
                        *byte = pattern[index % pattern.len()];
                    }
                }
            }
            JsValue::Object(object) => {
                let typed = matches!(
                    object.borrow().kind,
                    ObjectKind::TypedArray(_)
                        | ObjectKind::ArrayBuffer(_)
                        | ObjectKind::DataView(_)
                        | ObjectKind::Array(_)
                );
                if typed {
                    let other = shared::bytes_from_value(realm, fill.clone())?;
                    if !other.is_empty() {
                        for (index, byte) in bytes.iter_mut().enumerate() {
                            *byte = other[index % other.len()];
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(from_new_bytes(realm, bytes))
}

fn buffer_constructor(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let value = crate::builtins::arg(arguments, 0);
    match value {
        JsValue::Undefined => Ok(from_new_bytes(realm, Vec::new())),
        JsValue::Int(size) => {
            if size < 0 {
                return Err(realm.range_error("Invalid buffer size"));
            }
            let size = parse_size(realm, JsValue::Int(size))?;
            let encoding = encoding_at(realm, arguments, 2)?;
            allocate_buffer(realm, size, arguments.get(1), encoding)
        }
        JsValue::Float(size) => {
            if size < 0.0 {
                return Err(realm.range_error("Invalid buffer size"));
            }
            let size = parse_size(realm, JsValue::Float(size))?;
            let encoding = encoding_at(realm, arguments, 2)?;
            allocate_buffer(realm, size, arguments.get(1), encoding)
        }
        value => {
            let mut forwarded = vec![value];
            if let Some(second) = arguments.get(1) {
                forwarded.push(second.clone());
            }
            if let Some(third) = arguments.get(2) {
                forwarded.push(third.clone());
            }
            buffer_from(realm, &JsValue::Undefined, &forwarded)
        }
    }
}

fn buffer_from(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let value = crate::builtins::arg(arguments, 0);
    match value {
        JsValue::String(text_value) => {
            let encoding = encoding_at(realm, arguments, 1)?;
            let bytes = text::encode_string(text_value.as_str(), encoding)
                .map_err(|message| realm.type_error(message))?;
            Ok(from_new_bytes(realm, bytes))
        }
        JsValue::Object(object) => {
            enum Input {
                ArrayBuffer {
                    buffer: ObjRef,
                    bytes: ByteBuffer,
                    detached: bool,
                },
                TypedArray {
                    buffer: ObjRef,
                    bytes: ByteBuffer,
                    offset: usize,
                    byte_length: usize,
                    is_buffer: bool,
                    is_byte: bool,
                },
                Array(Vec<Option<JsValue>>),
                Other,
            }
            let input = {
                let data = object.borrow();
                match &data.kind {
                    ObjectKind::ArrayBuffer(buffer) => Input::ArrayBuffer {
                        buffer: object.clone(),
                        bytes: buffer.bytes.clone(),
                        detached: buffer.detached,
                    },
                    ObjectKind::TypedArray(array) => Input::TypedArray {
                        buffer: array.buffer.clone(),
                        bytes: array.bytes.clone(),
                        offset: array.byte_offset,
                        byte_length: array.byte_length(),
                        is_buffer: is_buffer(realm, &JsValue::Object(object.clone())),
                        is_byte: matches!(
                            array.kind,
                            TypedArrayKind::Uint8 | TypedArrayKind::Uint8Clamped
                        ),
                    },
                    ObjectKind::Array(array) => Input::Array(array.items.clone()),
                    _ => Input::Other,
                }
            };
            match input {
                Input::ArrayBuffer {
                    buffer,
                    bytes,
                    detached,
                } => {
                    let total = if detached {
                        0
                    } else {
                        bytes.borrow().len()
                    };
                    let offset = numeric_argument(realm, arguments, 1)?.unwrap_or(0.0);
                    if !offset.is_finite() || offset < 0.0 || offset.fract() != 0.0 {
                        return Err(realm.range_error("Invalid offset"));
                    }
                    let offset = offset as usize;
                    let length = match numeric_argument(realm, arguments, 2)? {
                        Some(length) => {
                            if !length.is_finite() || length < 0.0 || length.fract() != 0.0 {
                                return Err(realm.range_error("Invalid length"));
                            }
                            length as usize
                        }
                        None => total.saturating_sub(offset),
                    };
                    if offset > total || offset.saturating_add(length) > total {
                        return Err(realm.range_error(
                            "The value of \"offset\" is out of range",
                        ));
                    }
                    Ok(from_shared(realm, buffer, bytes, offset, length))
                }
                Input::TypedArray {
                    buffer,
                    bytes,
                    offset,
                    byte_length,
                    is_buffer,
                    is_byte,
                } => {
                    if is_buffer {
                        let source = {
                            let bytes = bytes.borrow();
                            bytes[offset..offset + byte_length].to_vec()
                        };
                        Ok(from_new_bytes(realm, source))
                    } else if is_byte {
                        let total = bytes.borrow().len();
                        if offset + byte_length > total {
                            return Err(realm.range_error("Invalid typed array view"));
                        }
                        Ok(from_shared(realm, buffer, bytes, offset, byte_length))
                    } else {
                        let source = {
                            let bytes = bytes.borrow();
                            bytes[offset..offset + byte_length].to_vec()
                        };
                        Ok(from_new_bytes(realm, source))
                    }
                }
                Input::Array(items) => {
                    let offset = match numeric_argument(realm, arguments, 1)? {
                        Some(value) => {
                            if value.is_nan() || value < 0.0 {
                                0
                            } else {
                                value as usize
                            }
                        }
                        None => 0,
                    };
                    let length = match numeric_argument(realm, arguments, 2)? {
                        Some(value) => {
                            if value.is_nan() || value < 0.0 {
                                0
                            } else {
                                value as usize
                            }
                        }
                        None => items.len().saturating_sub(offset),
                    };
                    let start = offset.min(items.len());
                    let end = start.saturating_add(length).min(items.len());
                    let mut bytes = Vec::with_capacity(end - start);
                    for item in &items[start..end] {
                        let Some(item) = item else {
                            bytes.push(0);
                            continue;
                        };
                        let number = crate::vm::to_number(realm, item.clone())?;
                        bytes.push((crate::vm::to_uint32(number) & 0xFF) as u8);
                    }
                    Ok(from_new_bytes(realm, bytes))
                }
                Input::Other => Err(realm.type_error(
                    "The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array",
                )),
            }
        }
        _ => Err(realm.type_error(
            "The first argument must be of type string or an instance of Buffer, ArrayBuffer, or Array",
        )),
    }
}

fn numeric_argument(
    realm: &mut Realm,
    arguments: &[JsValue],
    index: usize,
) -> JsResult<Option<f64>> {
    match arguments.get(index) {
        None | Some(JsValue::Undefined) | Some(JsValue::Null) => Ok(None),
        Some(value) => {
            let number = crate::vm::to_number(realm, value.clone())?;
            Ok(Some(number))
        }
    }
}

fn buffer_alloc(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let size = parse_size(realm, crate::builtins::arg(arguments, 0))?;
    let encoding = encoding_at(realm, arguments, 2)?;
    allocate_buffer(realm, size, arguments.get(1), encoding)
}

fn buffer_alloc_unsafe(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let size = parse_size(realm, crate::builtins::arg(arguments, 0))?;
    allocate_buffer(realm, size, None, "utf-8")
}

fn buffer_is_buffer(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    Ok(JsValue::Bool(is_buffer(
        realm,
        &crate::builtins::arg(arguments, 0),
    )))
}

fn buffer_is_encoding(
    _realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let value = crate::builtins::arg(arguments, 0);
    let JsValue::String(text_value) = value else {
        return Ok(JsValue::Bool(false));
    };
    Ok(JsValue::Bool(
        text::normalize_node_encoding(text_value.as_str()).is_some(),
    ))
}

fn buffer_byte_length(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let value = crate::builtins::arg(arguments, 0);
    match value {
        JsValue::String(text_value) => {
            let encoding = encoding_at(realm, arguments, 1)?;
            let bytes = text::encode_string(text_value.as_str(), encoding)
                .map_err(|message| realm.type_error(message))?;
            Ok(JsValue::number(bytes.len() as f64))
        }
        JsValue::Object(object) => {
            let length = {
                let data = object.borrow();
                match &data.kind {
                    ObjectKind::TypedArray(array) => Some(array.byte_length()),
                    ObjectKind::DataView(view) => Some(view.byte_length),
                    ObjectKind::ArrayBuffer(buffer) => {
                        Some(if buffer.detached { 0 } else { buffer.bytes.borrow().len() })
                    }
                    _ => None,
                }
            };
            match length {
                Some(length) => Ok(JsValue::number(length as f64)),
                None => Err(realm.type_error(
                    "The \"string\" argument must be of type string or an instance of Buffer or ArrayBuffer",
                )),
            }
        }
        _ => Err(realm.type_error(
            "The \"string\" argument must be of type string or an instance of Buffer or ArrayBuffer",
        )),
    }
}

fn item_bytes(realm: &Realm, value: &JsValue) -> JsResult<Vec<u8>> {
    let JsValue::Object(object) = value else {
        return Err(realm.type_error(
            "The \"list\" argument must be an instance of Buffer or Uint8Array",
        ));
    };
    let data = object.borrow();
    match &data.kind {
        ObjectKind::TypedArray(array) => {
            let bytes = array.bytes.borrow();
            let start = array.byte_offset;
            let end = start + array.byte_length();
            if end <= bytes.len() {
                Ok(bytes[start..end].to_vec())
            } else {
                Ok(Vec::new())
            }
        }
        _ => Err(realm.type_error(
            "The \"list\" argument must be an instance of Buffer or Uint8Array",
        )),
    }
}

fn buffer_concat(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let items = crate::vm::iterable_items(realm, crate::builtins::arg(arguments, 0))?;
    let mut chunks = Vec::with_capacity(items.len());
    let mut total = 0usize;
    for item in &items {
        let bytes = item_bytes(realm, item)?;
        total = total.saturating_add(bytes.len());
        chunks.push(bytes);
    }
    let length = match numeric_argument(realm, arguments, 1)? {
        Some(value) => {
            if !value.is_finite() || value < 0.0 || value.fract() != 0.0 {
                return Err(realm.range_error("Invalid totalLength"));
            }
            if value > MAX_BUFFER_SIZE as f64 {
                return Err(realm.range_error(
                    "The value of \"totalLength\" is out of range",
                ));
            }
            value as usize
        }
        None => total,
    };
    if total > MAX_BUFFER_SIZE || length > MAX_BUFFER_SIZE {
        return Err(realm.range_error("Invalid totalLength"));
    }
    let mut output = vec![0u8; length];
    let mut position = 0usize;
    for chunk in chunks {
        if position >= length {
            break;
        }
        let count = chunk.len().min(length - position);
        output[position..position + count].copy_from_slice(&chunk[..count]);
        position += count;
    }
    Ok(from_new_bytes(realm, output))
}

fn buffer_compare(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let left = item_bytes(realm, &crate::builtins::arg(arguments, 0))?;
    let right = item_bytes(realm, &crate::builtins::arg(arguments, 1))?;
    Ok(JsValue::number(match left.cmp(&right) {
        std::cmp::Ordering::Less => -1.0,
        std::cmp::Ordering::Equal => 0.0,
        std::cmp::Ordering::Greater => 1.0,
    }))
}

fn slice_bound(realm: &mut Realm, value: Option<&JsValue>, default: usize, len: usize) -> JsResult<usize> {
    let Some(value) = value else {
        return Ok(default.min(len));
    };
    if value.is_undefined() {
        return Ok(default.min(len));
    }
    let number = crate::vm::to_number(realm, value.clone())?;
    if number.is_nan() || number <= 0.0 {
        return Ok(0);
    }
    if !number.is_finite() || number >= len as f64 {
        return Ok(len);
    }
    Ok(number.trunc() as usize)
}

fn buffer_to_string(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let data = buffer_data(realm, this)?;
    let encoding = encoding_at(realm, arguments, 0)?;
    let slice = {
        let bytes = data.bytes.borrow();
        let view_len = data.length;
        let start = slice_bound(realm, arguments.get(1), 0, view_len)?;
        let end = slice_bound(realm, arguments.get(2), view_len, view_len)?;
        let end = end.max(start);
        let absolute_start = data.byte_offset + start;
        let absolute_end = data.byte_offset + end;
        if absolute_end <= bytes.len() {
            bytes[absolute_start..absolute_end].to_vec()
        } else {
            Vec::new()
        }
    };
    let result = match encoding {
        "hex" => text::encode_hex(&slice),
        "base64" => text::base64_encode(&slice),
        "base64url" => text::base64_encode(&slice)
            .replace('+', "-")
            .replace('/', "_")
            .trim_end_matches('=')
            .to_string(),
        other => text::decode_bytes(&slice, other, false)
            .map_err(|message| realm.type_error(message))?,
    };
    Ok(JsValue::string(result))
}

fn buffer_write(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let data = buffer_data(realm, this)?;
    let string = crate::vm::to_string(realm, crate::builtins::arg(arguments, 0))?;
    let mut offset = 0usize;
    let mut length: Option<usize> = None;
    let mut encoding = "utf-8";
    if let Some(second) = arguments.get(1)
        && !second.is_undefined()
        && !second.is_null()
    {
        if second.is_string() {
            encoding = encoding_at(realm, arguments, 1)?;
        } else {
            let number = crate::vm::to_number(realm, second.clone())?;
            if !number.is_finite() || number < 0.0 || number.fract() != 0.0 {
                return Err(realm.range_error("The value of \"offset\" is out of range"));
            }
            if number > data.byte_length() as f64 {
                return Err(realm.range_error("The value of \"offset\" is out of range"));
            }
            offset = number as usize;
            match arguments.get(2) {
                Some(value) if value.is_string() => {
                    encoding = encoding_at(realm, arguments, 2)?;
                }
                Some(value) if !value.is_undefined() && !value.is_null() => {
                    let number = crate::vm::to_number(realm, value.clone())?;
                    if !number.is_finite() || number < 0.0 || number.fract() != 0.0 {
                        return Err(realm.range_error(
                            "The value of \"length\" is out of range",
                        ));
                    }
                    length = Some(number as usize);
                    if let Some(enc) = arguments.get(3)
                        && !enc.is_undefined()
                        && !enc.is_null()
                    {
                        encoding = encoding_at(realm, arguments, 3)?;
                    }
                }
                _ => {}
            }
        }
    }
    let encoded = text::encode_string(&string, encoding)
        .map_err(|message| realm.type_error(message))?;
    let view_len = data.length;
    if offset > view_len {
        return Err(realm.range_error("The value of \"offset\" is out of range"));
    }
    let remaining = view_len - offset;
    let max_length = length.unwrap_or(remaining).min(remaining);
    let count = encoded.len().min(max_length);
    if count > 0 {
        let mut bytes = data.bytes.borrow_mut();
        let start = data.byte_offset + offset;
        if start + count <= bytes.len() {
            bytes[start..start + count].copy_from_slice(&encoded[..count]);
        }
    }
    Ok(JsValue::number(count as f64))
}

fn buffer_equals(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let left = bytes_of_view(realm, this)?;
    let right = bytes_of_view(realm, &crate::builtins::arg(arguments, 0))?;
    Ok(JsValue::Bool(left == right))
}

fn buffer_compare_to(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let left = bytes_of_view(realm, this)?;
    let right = bytes_of_view(realm, &crate::builtins::arg(arguments, 0))?;
    Ok(JsValue::number(match left.cmp(&right) {
        std::cmp::Ordering::Less => -1.0,
        std::cmp::Ordering::Equal => 0.0,
        std::cmp::Ordering::Greater => 1.0,
    }))
}

fn bytes_of_view(realm: &mut Realm, value: &JsValue) -> JsResult<Vec<u8>> {
    let data = buffer_data(realm, value)?;
    let bytes = data.bytes.borrow();
    let end = data.byte_offset + data.byte_length();
    if end <= bytes.len() {
        Ok(bytes[data.byte_offset..end].to_vec())
    } else {
        Ok(Vec::new())
    }
}

fn buffer_slice(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let data = buffer_data(realm, this)?;
    let length = data.length;
    let start = crate::builtins::normalize_index(
        crate::builtins::arg_number_or(realm, arguments, 0, 0.0)?,
        length,
    );
    let end = crate::builtins::normalize_index(
        crate::builtins::arg_number_or(realm, arguments, 1, length as f64)?,
        length,
    );
    let end = end.max(start);
    Ok(from_shared(
        realm,
        data.buffer,
        data.bytes,
        data.byte_offset + start,
        end - start,
    ))
}

fn buffer_copy(
    realm: &mut Realm,
    this: &JsValue,
    arguments: &[JsValue],
) -> JsResult<JsValue> {
    let source = buffer_data(realm, this)?;
    let target_value = crate::builtins::arg(arguments, 0);
    let target = buffer_data(realm, &target_value)?;
    let source_len = source.byte_length();
    let source_start_number = match arguments.get(2) {
        None | Some(JsValue::Undefined) | Some(JsValue::Null) => 0.0,
        Some(value) => crate::vm::to_number(realm, value.clone())?,
    };
    let source_start = if source_start_number.is_nan() || source_start_number <= 0.0 {
        0
    } else {
        source_start_number.trunc() as usize
    };
    if !source_start_number.is_finite() && source_start_number > 0.0 {
        return Err(realm.range_error(
            "The value of \"sourceStart\" is out of range",
        ));
    }
    if source_start > source_len {
        return Err(realm.range_error(
            "The value of \"sourceStart\" is out of range",
        ));
    }
    let source_end_number = match arguments.get(3) {
        None | Some(JsValue::Undefined) | Some(JsValue::Null) => source_len as f64,
        Some(value) => crate::vm::to_number(realm, value.clone())?,
    };
    let source_end = if source_end_number.is_nan() || source_end_number <= 0.0 {
        0
    } else if !source_end_number.is_finite() || source_end_number >= source_len as f64 {
        source_len
    } else {
        source_end_number.trunc() as usize
    };
    if source_end <= source_start {
        return Ok(JsValue::number(0.0));
    }
    let target_start_number = match arguments.get(1) {
        None | Some(JsValue::Undefined) | Some(JsValue::Null) => 0.0,
        Some(value) => crate::vm::to_number(realm, value.clone())?,
    };
    let target_len = target.byte_length();
    if target_start_number < 0.0 {
        return Err(realm.range_error(
            "The value of \"targetStart\" is out of range",
        ));
    }
    let target_start = if target_start_number.is_nan() {
        0
    } else {
        target_start_number.trunc() as usize
    };
    if target_start >= target_len {
        return Ok(JsValue::number(0.0));
    }
    let count = (source_end - source_start).min(target_len - target_start);
    {
        let source_bytes = source.bytes.borrow();
        let source_slice = {
            let start = source.byte_offset + source_start;
            let end = start + count;
            if end <= source_bytes.len() {
                source_bytes[start..end].to_vec()
            } else {
                Vec::new()
            }
        };
        let mut target_bytes = target.bytes.borrow_mut();
        let target_offset = target.byte_offset + target_start;
        if target_offset + source_slice.len() <= target_bytes.len() {
            target_bytes[target_offset..target_offset + source_slice.len()]
                .copy_from_slice(&source_slice);
        }
    }
    Ok(JsValue::number(count as f64))
}

fn buffer_to_json(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let bytes = bytes_of_view(realm, this)?;
    let object = realm.object();
    shared::set_property(&object, "type", JsValue::string("Buffer"));
    let data = bytes
        .into_iter()
        .map(|byte| JsValue::Int(byte as i32))
        .collect();
    shared::set_property(&object, "data", JsValue::Object(realm.array(data)));
    Ok(JsValue::Object(object))
}

fn buffer_inspect(
    realm: &mut Realm,
    this: &JsValue,
    _arguments: &[JsValue],
) -> JsResult<JsValue> {
    let bytes = bytes_of_view(realm, this)?;
    let hex = bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    Ok(JsValue::string(format!("<Buffer {hex}>")))
}

fn numeric_offset(
    realm: &mut Realm,
    arguments: &[JsValue],
    index: usize,
    width: usize,
    byte_length: usize,
) -> JsResult<usize> {
    let offset = match arguments.get(index) {
        None | Some(JsValue::Undefined) | Some(JsValue::Null) => 0.0,
        Some(value) => crate::vm::to_number(realm, value.clone())?,
    };
    if !offset.is_finite() || offset < 0.0 || offset.fract() != 0.0 {
        return Err(realm.range_error(
            "The value of \"offset\" is out of range",
        ));
    }
    let offset = offset as usize;
    if offset.checked_add(width).is_none_or(|end| end > byte_length) {
        return Err(realm.range_error(
            "Attempt to access memory outside buffer bounds",
        ));
    }
    Ok(offset)
}

fn write_at(data: &TypedArrayData, offset: usize, encoded: &[u8]) {
    let mut bytes = data.bytes.borrow_mut();
    let start = data.byte_offset + offset;
    let end = start + encoded.len();
    if end <= bytes.len() {
        bytes[start..end].copy_from_slice(encoded);
    }
}

fn encode_uint8(realm: &mut Realm, value: JsValue) -> JsResult<Vec<u8>> {
    let number = crate::vm::to_number(realm, value)?;
    Ok(vec![(crate::vm::to_uint32(number) & 0xFF) as u8])
}
fn encode_int8(realm: &mut Realm, value: JsValue) -> JsResult<Vec<u8>> {
    let number = crate::vm::to_number(realm, value)?;
    Ok(vec![(crate::vm::to_int32(number) as i8) as u8])
}
fn encode_u16(realm: &mut Realm, value: JsValue, be: bool) -> JsResult<Vec<u8>> {
    let number = crate::vm::to_uint32(crate::vm::to_number(realm, value)?) as u16;
    Ok(if be {
        number.to_be_bytes().to_vec()
    } else {
        number.to_le_bytes().to_vec()
    })
}
fn encode_i16(realm: &mut Realm, value: JsValue, be: bool) -> JsResult<Vec<u8>> {
    let number = crate::vm::to_int32(crate::vm::to_number(realm, value)?) as i16;
    Ok(if be {
        number.to_be_bytes().to_vec()
    } else {
        number.to_le_bytes().to_vec()
    })
}
fn encode_u32(realm: &mut Realm, value: JsValue, be: bool) -> JsResult<Vec<u8>> {
    let number = crate::vm::to_uint32(crate::vm::to_number(realm, value)?);
    Ok(if be {
        number.to_be_bytes().to_vec()
    } else {
        number.to_le_bytes().to_vec()
    })
}
fn encode_i32(realm: &mut Realm, value: JsValue, be: bool) -> JsResult<Vec<u8>> {
    let number = crate::vm::to_int32(crate::vm::to_number(realm, value)?);
    Ok(if be {
        number.to_be_bytes().to_vec()
    } else {
        number.to_le_bytes().to_vec()
    })
}
fn encode_f32(realm: &mut Realm, value: JsValue, be: bool) -> JsResult<Vec<u8>> {
    let number = crate::vm::to_number(realm, value)? as f32;
    Ok(if be {
        number.to_be_bytes().to_vec()
    } else {
        number.to_le_bytes().to_vec()
    })
}
fn encode_f64(realm: &mut Realm, value: JsValue, be: bool) -> JsResult<Vec<u8>> {
    let number = crate::vm::to_number(realm, value)?;
    Ok(if be {
        number.to_be_bytes().to_vec()
    } else {
        number.to_le_bytes().to_vec()
    })
}
fn encode_bigint(realm: &mut Realm, value: JsValue, be: bool, signed: bool) -> JsResult<Vec<u8>> {
    let bigint = crate::coerce::to_bigint_conversion(realm, value)?;
    let raw = if signed {
        bigint.to_i64() as u64
    } else {
        bigint.to_u64()
    };
    Ok(if be {
        raw.to_be_bytes().to_vec()
    } else {
        raw.to_le_bytes().to_vec()
    })
}

macro_rules! define_write_method {
    ($name:ident, $width:expr, $encode:expr) => {
        fn $name(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
            let data = buffer_data(realm, this)?;
            let offset = numeric_offset(realm, arguments, 1, $width, data.byte_length())?;
            let value = crate::builtins::arg(arguments, 0);
            let encoded = $encode(realm, value)?;
            write_at(&data, offset, &encoded);
            Ok(JsValue::number((offset + $width) as f64))
        }
    };
}

define_write_method!(write_uint8, 1, encode_uint8);
define_write_method!(write_int8, 1, encode_int8);
define_write_method!(write_uint16_be, 2, |realm, value| encode_u16(realm, value, true));
define_write_method!(write_uint16_le, 2, |realm, value| encode_u16(realm, value, false));
define_write_method!(write_int16_be, 2, |realm, value| encode_i16(realm, value, true));
define_write_method!(write_int16_le, 2, |realm, value| encode_i16(realm, value, false));
define_write_method!(write_uint32_be, 4, |realm, value| encode_u32(realm, value, true));
define_write_method!(write_uint32_le, 4, |realm, value| encode_u32(realm, value, false));
define_write_method!(write_int32_be, 4, |realm, value| encode_i32(realm, value, true));
define_write_method!(write_int32_le, 4, |realm, value| encode_i32(realm, value, false));
define_write_method!(write_float_be, 4, |realm, value| encode_f32(realm, value, true));
define_write_method!(write_float_le, 4, |realm, value| encode_f32(realm, value, false));
define_write_method!(write_double_be, 8, |realm, value| encode_f64(realm, value, true));
define_write_method!(write_double_le, 8, |realm, value| encode_f64(realm, value, false));
define_write_method!(write_bigint64_be, 8, |realm, value| encode_bigint(realm, value, true, true));
define_write_method!(write_bigint64_le, 8, |realm, value| encode_bigint(realm, value, false, true));
define_write_method!(write_biguint64_be, 8, |realm, value| encode_bigint(realm, value, true, false));
define_write_method!(write_biguint64_le, 8, |realm, value| encode_bigint(realm, value, false, false));

macro_rules! define_read_method {
    ($name:ident, $width:expr, $decode:expr) => {
        fn $name(realm: &mut Realm, this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
            let data = buffer_data(realm, this)?;
            let offset = numeric_offset(realm, arguments, 0, $width, data.byte_length())?;
            let bytes = data.bytes.borrow();
            let start = data.byte_offset + offset;
            let slice = &bytes[start..start + $width];
            Ok($decode(slice))
        }
    };
}

define_read_method!(read_uint8, 1, |slice: &[u8]| JsValue::Int(slice[0] as i32));
define_read_method!(read_int8, 1, |slice: &[u8]| JsValue::Int(slice[0] as i8 as i32));
define_read_method!(read_uint16_be, 2, |slice: &[u8]| JsValue::Int(
    u16::from_be_bytes([slice[0], slice[1]]) as i32
));
define_read_method!(read_uint16_le, 2, |slice: &[u8]| JsValue::Int(
    u16::from_le_bytes([slice[0], slice[1]]) as i32
));
define_read_method!(read_int16_be, 2, |slice: &[u8]| JsValue::Int(
    i16::from_be_bytes([slice[0], slice[1]]) as i32
));
define_read_method!(read_int16_le, 2, |slice: &[u8]| JsValue::Int(
    i16::from_le_bytes([slice[0], slice[1]]) as i32
));
define_read_method!(read_uint32_be, 4, |slice: &[u8]| JsValue::number(
    u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]) as f64
));
define_read_method!(read_uint32_le, 4, |slice: &[u8]| JsValue::number(
    u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]) as f64
));
define_read_method!(read_int32_be, 4, |slice: &[u8]| JsValue::Int(
    i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]])
));
define_read_method!(read_int32_le, 4, |slice: &[u8]| JsValue::Int(
    i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
));
define_read_method!(read_float_be, 4, |slice: &[u8]| JsValue::number(
    f32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]) as f64
));
define_read_method!(read_float_le, 4, |slice: &[u8]| JsValue::number(
    f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]) as f64
));
define_read_method!(read_double_be, 8, |slice: &[u8]| JsValue::number(
    f64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7]
    ])
));
define_read_method!(read_double_le, 8, |slice: &[u8]| JsValue::number(
    f64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7]
    ])
));
define_read_method!(read_bigint64_be, 8, |slice: &[u8]| JsValue::BigInt(
    crate::bigint::BigInt::from_i64(i64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7]
    ]))
));
define_read_method!(read_bigint64_le, 8, |slice: &[u8]| JsValue::BigInt(
    crate::bigint::BigInt::from_i64(i64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7]
    ]))
));
define_read_method!(read_biguint64_be, 8, |slice: &[u8]| JsValue::BigInt(
    crate::bigint::BigInt::from_u64(u64::from_be_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7]
    ]))
));
define_read_method!(read_biguint64_le, 8, |slice: &[u8]| JsValue::BigInt(
    crate::bigint::BigInt::from_u64(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7]
    ]))
));

pub(crate) fn install(realm: &mut Realm) {
    let (constructor, prototype) =
        shared::install_global_class(realm, "Buffer", 1, buffer_constructor);
    if let Some(uint8_proto) = realm
        .typed_array_protos
        .get(&TypedArrayKind::Uint8)
        .cloned()
    {
        prototype.borrow_mut().set_proto(Some(uint8_proto));
    }
    shared::set_method(realm, &constructor, "from", 3, buffer_from);
    shared::set_method(realm, &constructor, "alloc", 3, buffer_alloc);
    shared::set_method(realm, &constructor, "allocUnsafe", 1, buffer_alloc_unsafe);
    shared::set_method(realm, &constructor, "allocUnsafeSlow", 1, buffer_alloc_unsafe);
    shared::set_method(realm, &constructor, "isBuffer", 1, buffer_is_buffer);
    shared::set_method(realm, &constructor, "isEncoding", 1, buffer_is_encoding);
    shared::set_method(realm, &constructor, "byteLength", 2, buffer_byte_length);
    shared::set_method(realm, &constructor, "concat", 2, buffer_concat);
    shared::set_method(realm, &constructor, "compare", 2, buffer_compare);

    shared::set_method(realm, &prototype, "toString", 3, buffer_to_string);
    shared::set_method(realm, &prototype, "write", 4, buffer_write);
    shared::set_method(realm, &prototype, "equals", 1, buffer_equals);
    shared::set_method(realm, &prototype, "compare", 1, buffer_compare_to);
    shared::set_method(realm, &prototype, "slice", 2, buffer_slice);
    shared::set_method(realm, &prototype, "subarray", 2, buffer_slice);
    shared::set_method(realm, &prototype, "copy", 4, buffer_copy);
    shared::set_method(realm, &prototype, "toJSON", 0, buffer_to_json);
    shared::set_method(realm, &prototype, "writeUInt8", 2, write_uint8);
    shared::set_method(realm, &prototype, "writeInt8", 2, write_int8);
    shared::set_method(realm, &prototype, "writeUInt16BE", 2, write_uint16_be);
    shared::set_method(realm, &prototype, "writeUInt16LE", 2, write_uint16_le);
    shared::set_method(realm, &prototype, "writeInt16BE", 2, write_int16_be);
    shared::set_method(realm, &prototype, "writeInt16LE", 2, write_int16_le);
    shared::set_method(realm, &prototype, "writeUInt32BE", 2, write_uint32_be);
    shared::set_method(realm, &prototype, "writeUInt32LE", 2, write_uint32_le);
    shared::set_method(realm, &prototype, "writeInt32BE", 2, write_int32_be);
    shared::set_method(realm, &prototype, "writeInt32LE", 2, write_int32_le);
    shared::set_method(realm, &prototype, "writeFloatBE", 2, write_float_be);
    shared::set_method(realm, &prototype, "writeFloatLE", 2, write_float_le);
    shared::set_method(realm, &prototype, "writeDoubleBE", 2, write_double_be);
    shared::set_method(realm, &prototype, "writeDoubleLE", 2, write_double_le);
    shared::set_method(realm, &prototype, "writeBigInt64BE", 2, write_bigint64_be);
    shared::set_method(realm, &prototype, "writeBigInt64LE", 2, write_bigint64_le);
    shared::set_method(realm, &prototype, "writeBigUInt64BE", 2, write_biguint64_be);
    shared::set_method(realm, &prototype, "writeBigUInt64LE", 2, write_biguint64_le);
    shared::set_method(realm, &prototype, "readUInt8", 1, read_uint8);
    shared::set_method(realm, &prototype, "readInt8", 1, read_int8);
    shared::set_method(realm, &prototype, "readUInt16BE", 1, read_uint16_be);
    shared::set_method(realm, &prototype, "readUInt16LE", 1, read_uint16_le);
    shared::set_method(realm, &prototype, "readInt16BE", 1, read_int16_be);
    shared::set_method(realm, &prototype, "readInt16LE", 1, read_int16_le);
    shared::set_method(realm, &prototype, "readUInt32BE", 1, read_uint32_be);
    shared::set_method(realm, &prototype, "readUInt32LE", 1, read_uint32_le);
    shared::set_method(realm, &prototype, "readInt32BE", 1, read_int32_be);
    shared::set_method(realm, &prototype, "readInt32LE", 1, read_int32_le);
    shared::set_method(realm, &prototype, "readFloatBE", 1, read_float_be);
    shared::set_method(realm, &prototype, "readFloatLE", 1, read_float_le);
    shared::set_method(realm, &prototype, "readDoubleBE", 1, read_double_be);
    shared::set_method(realm, &prototype, "readDoubleLE", 1, read_double_le);
    shared::set_method(realm, &prototype, "readBigInt64BE", 1, read_bigint64_be);
    shared::set_method(realm, &prototype, "readBigInt64LE", 1, read_bigint64_le);
    shared::set_method(realm, &prototype, "readBigUInt64BE", 1, read_biguint64_be);
    shared::set_method(realm, &prototype, "readBigUInt64LE", 1, read_biguint64_le);

    let to_string_tag = realm.well_known_symbol("toStringTag");
    shared::set_method_symbol(
        realm,
        &prototype,
        to_string_tag,
        "[Symbol.toStringTag]",
        0,
        |_realm, _this, _arguments| Ok(JsValue::string("Uint8Array")),
    );
    let inspect_symbol = realm.well_known_symbol("nodejs.util.inspect.custom");
    let inspect_function = realm.native_function("inspect", 0, buffer_inspect);
    prototype.borrow_mut().define(
        PropKey::Symbol(inspect_symbol),
        Property::hidden(inspect_function),
    );
    let atob = realm.native_function("atob", 1, atob);
    let btoa = realm.native_function("btoa", 1, btoa);
    let global = realm.global.clone();
    shared::set_property(&global, "atob", atob);
    shared::set_property(&global, "btoa", btoa);
    blob::install(realm);
}

fn atob(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = crate::builtins::arg(arguments, 0);
    let text = crate::vm::to_string(realm, value)?;
    let bytes = text::base64_decode(&text)
        .map_err(|message| realm.error_object("Error", &message))?;
    let decoded: String = bytes.into_iter().map(|byte| byte as char).collect();
    Ok(JsValue::string(decoded))
}

fn btoa(realm: &mut Realm, _this: &JsValue, arguments: &[JsValue]) -> JsResult<JsValue> {
    let value = crate::builtins::arg(arguments, 0);
    let text = crate::vm::to_string(realm, value)?;
    let bytes: Vec<u8> = text.encode_utf16().map(|unit| (unit & 0xFF) as u8).collect();
    Ok(JsValue::string(text::base64_encode(&bytes)))
}

pub(crate) fn module(realm: &mut Realm) -> JsValue {
    let module = realm.object();
    let buffer = realm.global_get("Buffer");
    shared::set_property(&module, "Buffer", buffer.clone());
    if let Some(object) = buffer.as_object() {
        for name in [
            "from",
            "alloc",
            "allocUnsafe",
            "allocUnsafeSlow",
            "isBuffer",
            "isEncoding",
            "byteLength",
            "concat",
            "compare",
        ] {
            let value = object.get(name);
            if !value.is_undefined() {
                shared::set_property(&module, name, value);
            }
        }
    }
    shared::set_property(&module, "Blob", realm.global_get("Blob"));
    shared::set_property(&module, "File", realm.global_get("File"));
    shared::set_property(&module, "atob", realm.global_get("atob"));
    shared::set_property(&module, "btoa", realm.global_get("btoa"));
    let constants = realm.object();
    shared::set_property(
        &constants,
        "MAX_LENGTH",
        JsValue::number(u32::MAX as f64),
    );
    shared::set_property(
        &constants,
        "MAX_STRING_LENGTH",
        JsValue::number(((1u64 << 30) - 1) as f64),
    );
    shared::set_property(&module, "constants", JsValue::Object(constants));
    JsValue::Object(module)
}
