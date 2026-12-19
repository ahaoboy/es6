//! [`FromJs`] implementations for standard Rust types.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, LinkedList, VecDeque};
use std::hash::{BuildHasher, Hash};
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime};

use super::{FromAtom, FromJs, List, type_error, type_name};
use crate::api::{Array, Ctx, Function, Object, Value};
use crate::object::ObjectKind;
use crate::runtime::{Error, Result};
use crate::value::JsValue;
fn expect_number(value: &Value<'_>) -> Result<f64> {
    match &value.raw {
        JsValue::Int(value) => Ok(*value as f64),
        JsValue::Float(value) => Ok(*value),
        _ => Err(type_error(value, "a number")),
    }
}

/// Validate an exact integer in `[min, upper)` before converting it. The
/// exclusive upper bound avoids rounding at `MAX as f64` for 64-bit integers,
/// where `MAX` rounds up to the next power of two.
fn expect_integer(value: &Value<'_>, min: f64, upper: f64, name: &str) -> Result<f64> {
    let number = expect_number(value)?;
    if !number.is_finite() || number.fract() != 0.0 || number < min || number >= upper {
        return Err(Error::message(format!(
            "cannot convert JavaScript {} to {name}: out of range",
            type_name(&value.raw)
        )));
    }
    Ok(number)
}

fn expect_signed(value: &Value<'_>, bits: u32, name: &str) -> Result<f64> {
    let upper = 2f64.powi(bits as i32 - 1);
    expect_integer(value, -upper, upper, name)
}

fn expect_unsigned(value: &Value<'_>, bits: u32, name: &str) -> Result<f64> {
    let upper = 2f64.powi(bits as i32);
    expect_integer(value, 0.0, upper, name)
}
impl<'js> FromJs<'js> for JsValue {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(value.raw)
    }
}

impl<'js> FromJs<'js> for Value<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(value)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for List<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        T::from_js(ctx, value).map(List)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for Result<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        T::from_js(ctx, value).map(Ok)
    }
}

impl<'js> FromJs<'js> for () {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        if value.raw.is_nullish() {
            Ok(())
        } else {
            Err(type_error(&value, "undefined or null"))
        }
    }
}

impl<'js> FromJs<'js> for bool {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        match value.raw {
            JsValue::Bool(value) => Ok(value),
            _ => Err(type_error(&value, "a boolean")),
        }
    }
}

impl<'js> FromJs<'js> for i8 {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_signed(&value, 8, "i8")? as i8)
    }
}

impl<'js> FromJs<'js> for i16 {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_signed(&value, 16, "i16")? as i16)
    }
}

impl<'js> FromJs<'js> for i32 {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_signed(&value, 32, "i32")? as i32)
    }
}

impl<'js> FromJs<'js> for i64 {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_signed(&value, 64, "i64")? as i64)
    }
}

impl<'js> FromJs<'js> for isize {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_signed(&value, usize::BITS, "isize")? as isize)
    }
}

impl<'js> FromJs<'js> for u8 {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_unsigned(&value, 8, "u8")? as u8)
    }
}

impl<'js> FromJs<'js> for u16 {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_unsigned(&value, 16, "u16")? as u16)
    }
}

impl<'js> FromJs<'js> for u32 {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_unsigned(&value, 32, "u32")? as u32)
    }
}

impl<'js> FromJs<'js> for u64 {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_unsigned(&value, 64, "u64")? as u64)
    }
}

impl<'js> FromJs<'js> for usize {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_unsigned(&value, usize::BITS, "usize")? as usize)
    }
}

impl<'js> FromJs<'js> for f32 {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(expect_number(&value)? as f32)
    }
}

impl<'js> FromJs<'js> for f64 {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        expect_number(&value)
    }
}

impl<'js> FromJs<'js> for char {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let JsValue::String(text) = &value.raw else {
            return Err(type_error(&value, "a string"));
        };
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) => Ok(ch),
            _ => Err(Error::message("expected a single-character string")),
        }
    }
}

impl<'js> FromJs<'js> for String {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        match value.raw {
            JsValue::String(text) => Ok(text.to_string()),
            _ => Err(type_error(&value, "a string")),
        }
    }
}

impl<'js> FromJs<'js> for Object<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        value
            .as_object()
            .ok_or_else(|| type_error(&value, "an object"))
    }
}

impl<'js> FromJs<'js> for Array<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Array::from_value(&value).ok_or_else(|| type_error(&value, "an array"))
    }
}

impl<'js> FromJs<'js> for Function<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        value
            .as_function()
            .ok_or_else(|| type_error(&value, "a function"))
    }
}

impl<'js> FromJs<'js> for crate::object::Object {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        value
            .raw
            .as_object()
            .ok_or_else(|| type_error(&value, "an object"))
    }
}

impl<'js> FromJs<'js> for crate::object::Function {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        value
            .raw
            .as_function()
            .ok_or_else(|| type_error(&value, "a function"))
    }
}

impl<'js> FromJs<'js> for crate::object::Array {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let object = value
            .raw
            .as_object()
            .ok_or_else(|| type_error(&value, "an array"))?;
        crate::object::Array::from_object(object).ok_or_else(|| type_error(&value, "an array"))
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for Option<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        if value.raw.is_nullish() {
            Ok(None)
        } else {
            T::from_js(ctx, value).map(Some)
        }
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for Box<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        T::from_js(ctx, value).map(Box::new)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for Rc<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        T::from_js(ctx, value).map(Rc::new)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for Arc<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        T::from_js(ctx, value).map(Arc::new)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for Cell<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        T::from_js(ctx, value).map(Cell::new)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for RefCell<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        T::from_js(ctx, value).map(RefCell::new)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for Mutex<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        T::from_js(ctx, value).map(Mutex::new)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for RwLock<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        T::from_js(ctx, value).map(RwLock::new)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for Vec<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Array::from_js(ctx, value)?.iter::<T>().collect()
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for VecDeque<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Array::from_js(ctx, value)?.iter::<T>().collect()
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for LinkedList<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Array::from_js(ctx, value)?.iter::<T>().collect()
    }
}

impl<'js, T, S> FromJs<'js> for HashSet<T, S>
where
    T: FromJs<'js> + Eq + Hash,
    S: BuildHasher + Default,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Array::from_js(ctx, value)?.iter::<T>().collect()
    }
}

impl<'js, T> FromJs<'js> for BTreeSet<T>
where
    T: FromJs<'js> + Ord,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Array::from_js(ctx, value)?.iter::<T>().collect()
    }
}

impl<'js, T: FromJs<'js>, const N: usize> FromJs<'js> for [T; N] {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let array = Array::from_js(ctx, value)?;
        if array.len() != N {
            return Err(Error::message(format!(
                "expected a JavaScript array of length {N}, found {}",
                array.len()
            )));
        }
        let items: Vec<T> = array.iter::<T>().collect::<Result<_>>()?;
        items
            .try_into()
            .map_err(|_| Error::message("array conversion failed"))
    }
}

impl<'js, K, V, S> FromJs<'js> for HashMap<K, V, S>
where
    K: FromAtom<'js> + Eq + Hash,
    V: FromJs<'js>,
    S: BuildHasher + Default,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Object::from_js(ctx, value)?.props::<K, V>().collect()
    }
}

impl<'js, K, V> FromJs<'js> for BTreeMap<K, V>
where
    K: FromAtom<'js> + Ord,
    V: FromJs<'js>,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Object::from_js(ctx, value)?.props::<K, V>().collect()
    }
}

impl<'js, T, S> FromJs<'js> for hashbrown::HashSet<T, S>
where
    T: FromJs<'js> + Eq + Hash,
    S: BuildHasher + Default,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Array::from_js(ctx, value)?.iter::<T>().collect()
    }
}

impl<'js, T, S> FromJs<'js> for indexmap::IndexSet<T, S>
where
    T: FromJs<'js> + Eq + Hash,
    S: BuildHasher + Default,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Array::from_js(ctx, value)?.iter::<T>().collect()
    }
}

impl<'js, K, V, S> FromJs<'js> for hashbrown::HashMap<K, V, S>
where
    K: FromAtom<'js> + Eq + Hash,
    V: FromJs<'js>,
    S: BuildHasher + Default,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Object::from_js(ctx, value)?.props::<K, V>().collect()
    }
}

impl<'js, K, V, S> FromJs<'js> for indexmap::IndexMap<K, V, S>
where
    K: FromAtom<'js> + Eq + Hash,
    V: FromJs<'js>,
    S: BuildHasher + Default,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Object::from_js(ctx, value)?.props::<K, V>().collect()
    }
}

impl<'js> FromJs<'js> for SystemTime {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let object = value
            .as_object()
            .ok_or_else(|| type_error(&value, "a Date object"))?;
        let millis = {
            let raw = object.raw.to_ref();
            let data = raw.borrow();
            match &data.kind {
                ObjectKind::Date(millis) => *millis,
                _ => return Err(Error::message("expected a Date object")),
            }
        };
        if !millis.is_finite() {
            return Err(Error::message("Invalid Date"));
        }
        let millis = millis.trunc() as i64;
        if millis >= 0 {
            SystemTime::UNIX_EPOCH
                .checked_add(Duration::from_millis(millis as u64))
                .ok_or_else(|| Error::message("SystemTime timestamp is too large"))
        } else {
            SystemTime::UNIX_EPOCH
                .checked_sub(Duration::from_millis(millis.unsigned_abs()))
                .ok_or_else(|| Error::message("SystemTime timestamp is too small"))
        }
    }
}
macro_rules! tuple_from_impls {
    ($(($($name:ident),+) ($len:expr) [$($idx:tt),+])+) => {
        $(
            impl<'js, $($name: FromJs<'js>),+> FromJs<'js> for ($($name,)+) {
                fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
                    let array = Array::from_value(&value)
                        .ok_or_else(|| type_error(&value, "an array"))?;
                    if array.len() != $len {
                        return Err(Error::message(format!(
                            "expected a JavaScript array of length {}, found {}",
                            $len,
                            array.len()
                        )));
                    }
                    Ok(($(array.get::<$name>($idx)?,)+))
                }
            }
        )+
    };
}

tuple_from_impls! {
    (A) (1) [0]
    (A, B) (2) [0, 1]
    (A, B, C) (3) [0, 1, 2]
    (A, B, C, D) (4) [0, 1, 2, 3]
    (A, B, C, D, E) (5) [0, 1, 2, 3, 4]
    (A, B, C, D, E, F) (6) [0, 1, 2, 3, 4, 5]
    (A, B, C, D, E, F, G) (7) [0, 1, 2, 3, 4, 5, 6]
    (A, B, C, D, E, F, G, H) (8) [0, 1, 2, 3, 4, 5, 6, 7]
    (A, B, C, D, E, F, G, H, I) (9) [0, 1, 2, 3, 4, 5, 6, 7, 8]
    (A, B, C, D, E, F, G, H, I, J) (10) [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
    (A, B, C, D, E, F, G, H, I, J, K) (11) [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
    (A, B, C, D, E, F, G, H, I, J, K, L) (12) [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]
    (A, B, C, D, E, F, G, H, I, J, K, L, M) (13) [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
    (A, B, C, D, E, F, G, H, I, J, K, L, M, N) (14) [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]
    (A, B, C, D, E, F, G, H, I, J, K, L, M, N, O) (15) [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]
    (A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P) (16) [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]
}
