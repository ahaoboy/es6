//! Serde deserialization support for JavaScript values.
//!
//! [`JsValue`] implements [`serde::Deserializer`], so any Rust type deriving
//! `serde::Deserialize` can be built directly from a JS value:
//!
//! ```ignore
//! #[derive(serde::Deserialize)]
//! #[serde(rename_all = "camelCase")]
//! struct BenchResult { total_ms: f64 }
//!
//! let result: BenchResult = exports.get_serde("default")?;
//! ```
//!
//! Standalone values can be converted with [`from_js_value`].

use serde::Deserializer;
use serde::de::{
    self, DeserializeOwned, DeserializeSeed, EnumAccess, IntoDeserializer, MapAccess, SeqAccess,
    VariantAccess, Visitor,
};

use crate::object::{ObjectKind, PropKey};
use crate::runtime::{Error, Result};
use crate::value::JsValue;

impl de::Error for Error {
    fn custom<T: std::fmt::Display>(message: T) -> Self {
        Error::message(message.to_string())
    }
}

/// Deserialize a Rust value directly from a JavaScript value.
pub fn from_js_value<T: DeserializeOwned>(value: JsValue) -> Result<T> {
    T::deserialize(value)
}

fn expect_number(value: &JsValue) -> Result<f64> {
    match value {
        JsValue::Int(value) => Ok(*value as f64),
        JsValue::Float(value) => Ok(*value),
        _ => Err(Error::message("expected a number")),
    }
}

/// Validate an exact integer in `[min, upper)` before converting it. The
/// exclusive upper bound avoids rounding at `MAX as f64` for 64/128-bit
/// integers, where `MAX` rounds up to the next power of two.
fn expect_integer(value: &JsValue, min: f64, upper: f64, name: &str) -> Result<f64> {
    let number = expect_number(value)?;
    if !number.is_finite() || number.fract() != 0.0 || number < min || number >= upper {
        return Err(Error::message(format!("number is out of range for {name}")));
    }
    Ok(number)
}

fn expect_signed(value: &JsValue, bits: u32, name: &str) -> Result<f64> {
    let upper = 2f64.powi(bits as i32 - 1);
    expect_integer(value, -upper, upper, name)
}

fn expect_unsigned(value: &JsValue, bits: u32, name: &str) -> Result<f64> {
    let upper = 2f64.powi(bits as i32);
    expect_integer(value, 0.0, upper, name)
}

struct ObjectAccess {
    entries: std::vec::IntoIter<(String, JsValue)>,
    value: Option<JsValue>,
}

impl<'de> MapAccess<'de> for ObjectAccess {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        match self.entries.next() {
            Some((key, value)) => {
                self.value = Some(value);
                let deserializer: de::value::StringDeserializer<Error> = key.into_deserializer();
                seed.deserialize(deserializer).map(Some)
            }
            None => Ok(None),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        let value = self
            .value
            .take()
            .ok_or_else(|| Error::message("object value missing"))?;
        seed.deserialize(value)
    }
}

struct ArrayAccess {
    items: std::vec::IntoIter<JsValue>,
}

impl<'de> SeqAccess<'de> for ArrayAccess {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        match self.items.next() {
            Some(value) => seed.deserialize(value).map(Some),
            None => Ok(None),
        }
    }
}

struct EnumValue {
    name: String,
    value: JsValue,
}

impl<'de> EnumAccess<'de> for EnumValue {
    type Error = Error;
    type Variant = VariantValue;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self::Variant)> {
        let deserializer: de::value::StringDeserializer<Error> = self.name.into_deserializer();
        let variant = seed.deserialize(deserializer)?;
        Ok((variant, VariantValue { value: self.value }))
    }
}

struct VariantValue {
    value: JsValue,
}

impl<'de> VariantAccess<'de> for VariantValue {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        match self.value {
            JsValue::Undefined | JsValue::Null => Ok(()),
            _ => Err(Error::message("expected a unit enum variant")),
        }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> {
        seed.deserialize(self.value)
    }

    fn tuple_variant<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value> {
        self.value.deserialize_tuple(len, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        self.value.deserialize_struct("", fields, visitor)
    }
}

fn object_entries(object: &crate::object::Object) -> Result<Vec<(String, JsValue)>> {
    let raw = object.to_ref();
    let data = raw.borrow();
    if matches!(data.kind, ObjectKind::Array(_) | ObjectKind::TypedArray(_)) {
        return Err(Error::message("expected an object"));
    }
    let entries = data
        .enumerable_keys()
        .into_iter()
        .filter_map(|key| {
            let name = match &key {
                PropKey::Str(text) => Some(text.to_string()),
                PropKey::Index(index) => Some(index.to_string()),
                PropKey::Symbol(_) => None,
            }?;
            let value = data.get_own_value(&key)?;
            Some((name, value))
        })
        .collect();
    Ok(entries)
}

enum ObjectShape {
    Sequence,
    Map,
    Value(JsValue),
}

fn object_shape(object: &crate::object::ObjRef) -> ObjectShape {
    let data = object.borrow();
    match &data.kind {
        ObjectKind::Array(_) | ObjectKind::TypedArray(_) => ObjectShape::Sequence,
        ObjectKind::BoxedString(value) => ObjectShape::Value(JsValue::String(value.clone())),
        ObjectKind::BoxedNumber(value) => ObjectShape::Value(JsValue::number(*value)),
        ObjectKind::BoxedBool(value) => ObjectShape::Value(JsValue::Bool(*value)),
        _ => ObjectShape::Map,
    }
}

impl<'de> Deserializer<'de> for JsValue {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            JsValue::Undefined | JsValue::Null => visitor.visit_unit(),
            JsValue::Bool(value) => visitor.visit_bool(value),
            JsValue::Int(value) => visitor.visit_i32(value),
            JsValue::Float(value) => visitor.visit_f64(value),
            JsValue::String(value) => visitor.visit_string(value.to_string()),
            JsValue::Symbol(_) => Err(Error::message("symbols cannot be deserialized")),
            JsValue::BigInt(_) => Err(Error::message("bigints cannot be deserialized")),
            JsValue::Object(object) => match object_shape(&object) {
                ObjectShape::Sequence => JsValue::Object(object).deserialize_seq(visitor),
                ObjectShape::Map => JsValue::Object(object).deserialize_map(visitor),
                ObjectShape::Value(value) => value.deserialize_any(visitor),
            },
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            JsValue::Bool(value) => visitor.visit_bool(value),
            _ => Err(Error::message("expected a boolean")),
        }
    }

    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i8(expect_signed(&self, 8, "i8")? as i8)
    }

    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i16(expect_signed(&self, 16, "i16")? as i16)
    }

    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i32(expect_signed(&self, 32, "i32")? as i32)
    }

    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i64(expect_signed(&self, 64, "i64")? as i64)
    }

    fn deserialize_i128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i128(expect_signed(&self, 128, "i128")? as i128)
    }

    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u8(expect_unsigned(&self, 8, "u8")? as u8)
    }

    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u16(expect_unsigned(&self, 16, "u16")? as u16)
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u32(expect_unsigned(&self, 32, "u32")? as u32)
    }

    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u64(expect_unsigned(&self, 64, "u64")? as u64)
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u128(expect_unsigned(&self, 128, "u128")? as u128)
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_f32(expect_number(&self)? as f32)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_f64(expect_number(&self)?)
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            JsValue::String(value) => {
                let text = value.to_string();
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(ch), None) => visitor.visit_char(ch),
                    _ => Err(Error::message("expected a single-character string")),
                }
            }
            _ => Err(Error::message("expected a string")),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_string(visitor)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            JsValue::String(value) => visitor.visit_string(value.to_string()),
            _ => Err(Error::message("expected a string")),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.is_nullish() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            JsValue::Undefined | JsValue::Null => visitor.visit_unit(),
            _ => Err(Error::message("expected null or undefined")),
        }
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let object = self
            .as_object()
            .ok_or_else(|| Error::message("expected an array"))?;
        let items = {
            let raw = object.to_ref();
            let data = raw.borrow();
            match &data.kind {
                ObjectKind::Array(array) => {
                    let length = data.array_len().unwrap_or(array.items.len());
                    (0..length)
                        .map(|index| {
                            data.get_own_value(&PropKey::Index(index))
                                .unwrap_or(JsValue::Undefined)
                        })
                        .collect()
                }
                ObjectKind::TypedArray(array) => array.values(),
                _ => return Err(Error::message("expected an array")),
            }
        };
        visitor.visit_seq(ArrayAccess {
            items: items.into_iter(),
        })
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let object = self
            .as_object()
            .ok_or_else(|| Error::message("expected an object"))?;
        let entries = object_entries(&object)?;
        visitor.visit_map(ObjectAccess {
            entries: entries.into_iter(),
            value: None,
        })
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_map(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        match self {
            JsValue::String(name) => visitor.visit_enum(EnumValue {
                name: name.to_string(),
                value: JsValue::Undefined,
            }),
            JsValue::Object(object) => {
                let entries = object_entries(&crate::object::Object::from_ref(object))?;
                if entries.len() != 1 {
                    return Err(Error::message(
                        "expected an object with a single enum variant key",
                    ));
                }
                let (name, value) = entries.into_iter().next().unwrap();
                visitor.visit_enum(EnumValue { name, value })
            }
            _ => Err(Error::message("expected a string or object for enum")),
        }
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }

    serde::forward_to_deserialize_any! {
        bytes byte_buf unit_struct identifier
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Runtime;
    use std::collections::BTreeMap;

    #[derive(Debug, PartialEq, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Inner {
        name: String,
        values: Vec<i32>,
    }

    #[derive(Debug, PartialEq, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Outer {
        id: u64,
        enabled: bool,
        inner: Inner,
        map: BTreeMap<String, f64>,
        maybe: Option<String>,
        missing: Option<i32>,
        tuple: (i32, String),
        #[serde(default)]
        extra: String,
    }

    #[derive(Debug, PartialEq, serde::Deserialize)]
    enum Shape {
        Unit,
        Point(i32),
        Pair(i32, i32),
        Named { width: i32, height: i32 },
    }

    #[test]
    fn deserializes_nested_objects() {
        let runtime = Runtime::new().expect("runtime");
        let value = runtime
            .eval(
                r#"({
                    id: 42,
                    enabled: true,
                    inner: { name: "es6", values: [1, 2, 3] },
                    map: { a: 1.5, b: 2.5 },
                    maybe: "yes",
                    tuple: [7, "seven"],
                    extra: "kept",
                    unknown: { ignored: true }
                })"#,
            )
            .expect("eval object");
        let outer: Outer = from_js_value(value).expect("deserialize");
        assert_eq!(
            outer,
            Outer {
                id: 42,
                enabled: true,
                inner: Inner {
                    name: "es6".into(),
                    values: vec![1, 2, 3],
                },
                map: BTreeMap::from([("a".into(), 1.5), ("b".into(), 2.5)]),
                maybe: Some("yes".into()),
                missing: None,
                tuple: (7, "seven".into()),
                extra: "kept".into(),
            }
        );
    }

    #[test]
    fn deserializes_arrays_holes_and_typed_arrays() {
        let runtime = Runtime::new().expect("runtime");
        let sparse = runtime
            .eval("(function () { let a = [1, 2, 3]; delete a[1]; a.length = 4; return a; })()")
            .expect("eval sparse array");
        let values: Vec<Option<i32>> = from_js_value(sparse).expect("deserialize sparse");
        assert_eq!(values, vec![Some(1), None, Some(3), None]);

        let bytes = runtime
            .eval("new Uint8Array([1, 2, 255])")
            .expect("eval typed array");
        let values: Vec<u8> = from_js_value(bytes).expect("deserialize typed array");
        assert_eq!(values, vec![1, 2, 255]);
    }

    #[test]
    fn deserializes_enum_variants() {
        let runtime = Runtime::new().expect("runtime");
        let parse = |source: &str| {
            let value = runtime.eval(source).expect("eval enum");
            from_js_value::<Shape>(value).expect("deserialize enum")
        };
        assert_eq!(parse(r#""Unit""#), Shape::Unit);
        assert_eq!(parse("({ Point: 5 })"), Shape::Point(5));
        assert_eq!(parse("({ Pair: [2, 3] })"), Shape::Pair(2, 3));
        assert_eq!(
            parse("({ Named: { width: 4, height: 5 } })"),
            Shape::Named {
                width: 4,
                height: 5,
            }
        );
    }

    #[test]
    fn rejects_out_of_range_integers() {
        let too_big = JsValue::Float(18_446_744_073_709_551_616.0); // 2^64
        assert!(from_js_value::<u64>(too_big).is_err());
        let negative = JsValue::Int(-1);
        assert!(from_js_value::<u32>(negative).is_err());
        let fractional = JsValue::Float(1.5);
        assert!(from_js_value::<i32>(fractional).is_err());
    }

    #[test]
    fn object_get_serde_deserializes_module_export() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let exports = ctx
                .eval_module("main", "export default { id: 7, label: 'ok' };")
                .expect("eval module");
            #[derive(Debug, PartialEq, serde::Deserialize)]
            struct Export {
                id: u32,
                label: String,
            }
            let export: Export = exports.get_serde("default").expect("get_serde");
            assert_eq!(
                export,
                Export {
                    id: 7,
                    label: "ok".into(),
                }
            );
        });
    }
}
