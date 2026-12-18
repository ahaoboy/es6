//! Conversion between Rust values and JavaScript values.
//!
//! The design mirrors `rquickjs`: [`IntoJs`] converts a Rust value into a
//! context-bound [`Value`], and [`FromJs`] converts a [`Value`] back into a
//! Rust type. Both directions are fallible and receive the [`Ctx`] so
//! composite values (arrays, objects, functions) are created with the realm's
//! prototypes.
//!
//! Implementations for primitives, strings, options, tuples, references and
//! the standard collections are provided here. Domain types can implement
//! [`IntoJs`] and [`FromJs`] directly, or use the serde helpers on
//! [`crate::Object`] and [`crate::Value`].

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, LinkedList, VecDeque};
use std::fmt::Display;
use std::hash::{BuildHasher, Hash};
use std::rc::Rc;
use std::str::FromStr;
use std::sync::{Arc, Mutex, RwLock};

use crate::api::{Array, Ctx, Function, Object, Value};
use crate::runtime::{Error, Result};
use crate::value::JsValue;

/// Convert a Rust value into a JavaScript value in `ctx`.
pub trait IntoJs<'js> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>>;
}

/// Convert a JavaScript value into a Rust value.
pub trait FromJs<'js>: Sized {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self>;
}

fn value<'js>(ctx: &Ctx<'js>, raw: JsValue) -> Value<'js> {
    Value { raw, ctx: *ctx }
}

fn type_name(raw: &JsValue) -> &'static str {
    match raw {
        JsValue::Undefined => "undefined",
        JsValue::Null => "null",
        JsValue::Bool(_) => "boolean",
        JsValue::Int(_) | JsValue::Float(_) => "number",
        JsValue::String(_) => "string",
        JsValue::Symbol(_) => "symbol",
        JsValue::Object(object) if object.borrow().is_array() => "array",
        JsValue::Object(object) if object.borrow().is_function() => "function",
        JsValue::Object(_) => "object",
    }
}

fn type_error(value: &Value<'_>, expected: &str) -> Error {
    Error::message(format!(
        "expected {expected}, found JavaScript {}",
        type_name(&value.raw)
    ))
}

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

fn raw_object<'js>(ctx: &Ctx<'js>, object: crate::object::Object) -> Value<'js> {
    value(ctx, JsValue::Object(object.into_ref()))
}

fn array_from_iter<'js, T, I>(ctx: &Ctx<'js>, iter: I) -> Result<Value<'js>>
where
    T: IntoJs<'js>,
    I: IntoIterator<Item = T>,
{
    let array = ctx.array();
    for item in iter {
        array.push(item)?;
    }
    Ok(array.into_value())
}

fn collect_array<'js, T, C>(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<C>
where
    T: FromJs<'js>,
    C: FromIterator<T>,
{
    let array = Array::from_value(&value).ok_or_else(|| type_error(&value, "an array"))?;
    let mut items = Vec::with_capacity(array.len());
    for index in 0..array.len() {
        items.push(array.get::<T>(index)?);
    }
    Ok(items.into_iter().collect())
}

fn map_into_object<'js, K, V, I>(ctx: &Ctx<'js>, iter: I) -> Result<Value<'js>>
where
    K: ToString,
    V: IntoJs<'js>,
    I: IntoIterator<Item = (K, V)>,
{
    let object = ctx.object();
    for (key, item) in iter {
        object.set(&key.to_string(), item)?;
    }
    Ok(object.into_value())
}

fn map_from_object<'js, K, V, M>(ctx: &Ctx<'js>, value: Value<'js>) -> Result<M>
where
    K: FromStr,
    K::Err: Display,
    V: FromJs<'js>,
    M: Default + Extend<(K, V)>,
{
    let object = Object::from_js(ctx, value)?;
    let mut result = M::default();
    for key in object.raw.enumerable_keys() {
        let parsed = key
            .parse::<K>()
            .map_err(|error| Error::message(format!("invalid object key '{key}': {error}")))?;
        let item: Value<'js> = object.get(&key)?;
        result.extend(std::iter::once((parsed, V::from_js(ctx, item)?)));
    }
    Ok(result)
}

impl<'js> IntoJs<'js> for JsValue {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, self))
    }
}

impl<'js> IntoJs<'js> for Value<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self)
    }
}

impl<'js> IntoJs<'js> for () {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, JsValue::Undefined))
    }
}

impl<'js> IntoJs<'js> for bool {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, JsValue::Bool(self)))
    }
}

macro_rules! into_js_numbers {
    ($($type:ty),* $(,)?) => {
        $(
            impl<'js> IntoJs<'js> for $type {
                fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
                    Ok(value(ctx, JsValue::number(self as f64)))
                }
            }
        )*
    };
}

into_js_numbers!(i8, i16, i32, i64, u8, u16, u32, u64, isize, usize, f32, f64);

impl<'js> IntoJs<'js> for char {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, JsValue::string(self.to_string())))
    }
}

impl<'js> IntoJs<'js> for &str {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, JsValue::string(self)))
    }
}

impl<'js> IntoJs<'js> for String {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, JsValue::string(self)))
    }
}

impl<'js, T> IntoJs<'js> for &T
where
    T: IntoJs<'js> + Clone,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.clone().into_js(ctx)
    }
}

impl<'js> IntoJs<'js> for Object<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.into_value())
    }
}

impl<'js> IntoJs<'js> for Array<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.into_value())
    }
}

impl<'js> IntoJs<'js> for Function<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.into_value())
    }
}

impl<'js> IntoJs<'js> for crate::object::Object {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(raw_object(ctx, self))
    }
}

impl<'js> IntoJs<'js> for crate::object::Function {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(raw_object(ctx, self.as_object()))
    }
}

impl<'js> IntoJs<'js> for crate::object::Array {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(raw_object(ctx, self.into_object()))
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for Option<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        match self {
            Some(value) => value.into_js(ctx),
            None => Ok(value(ctx, JsValue::Undefined)),
        }
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for Box<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        (*self).into_js(ctx)
    }
}

impl<'js, T: IntoJs<'js> + Clone> IntoJs<'js> for Rc<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        (*self).clone().into_js(ctx)
    }
}

impl<'js, T: IntoJs<'js> + Clone> IntoJs<'js> for Arc<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        (*self).clone().into_js(ctx)
    }
}

impl<'js, T: IntoJs<'js> + Copy> IntoJs<'js> for Cell<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.into_inner().into_js(ctx)
    }
}

impl<'js, T: IntoJs<'js> + Clone> IntoJs<'js> for RefCell<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.into_inner().into_js(ctx)
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for Mutex<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.into_inner()
            .map_err(|_| Error::message("mutex was poisoned"))?
            .into_js(ctx)
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for RwLock<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.into_inner()
            .map_err(|_| Error::message("rwlock was poisoned"))?
            .into_js(ctx)
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for Vec<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        array_from_iter(ctx, self)
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for VecDeque<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        array_from_iter(ctx, self)
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for LinkedList<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        array_from_iter(ctx, self)
    }
}

impl<'js, T: IntoJs<'js>, S: BuildHasher> IntoJs<'js> for HashSet<T, S> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        array_from_iter(ctx, self)
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for BTreeSet<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        array_from_iter(ctx, self)
    }
}

impl<'js, T: IntoJs<'js>, const N: usize> IntoJs<'js> for [T; N] {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        array_from_iter(ctx, self)
    }
}

impl<'js, T> IntoJs<'js> for &[T]
where
    for<'a> &'a T: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let array = ctx.array();
        for item in self {
            array.push(item)?;
        }
        Ok(array.into_value())
    }
}

impl<'js, K, V, S> IntoJs<'js> for HashMap<K, V, S>
where
    K: ToString,
    V: IntoJs<'js>,
    S: BuildHasher,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        map_into_object(ctx, self)
    }
}

impl<'js, K, V> IntoJs<'js> for BTreeMap<K, V>
where
    K: ToString,
    V: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        map_into_object(ctx, self)
    }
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
        collect_array(ctx, value)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for VecDeque<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        collect_array(ctx, value)
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for LinkedList<T> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        collect_array(ctx, value)
    }
}

impl<'js, T, S> FromJs<'js> for HashSet<T, S>
where
    T: FromJs<'js> + Eq + Hash,
    S: BuildHasher + Default,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        collect_array(ctx, value)
    }
}

impl<'js, T> FromJs<'js> for BTreeSet<T>
where
    T: FromJs<'js> + Ord,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        collect_array(ctx, value)
    }
}

impl<'js, T: FromJs<'js>, const N: usize> FromJs<'js> for [T; N] {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let array = Array::from_value(&value).ok_or_else(|| type_error(&value, "an array"))?;
        if array.len() != N {
            return Err(Error::message(format!(
                "expected a JavaScript array of length {N}, found {}",
                array.len()
            )));
        }
        let mut items = Vec::with_capacity(N);
        for index in 0..N {
            items.push(array.get::<T>(index)?);
        }
        items
            .try_into()
            .map_err(|_| Error::message("array conversion failed"))
    }
}

impl<'js, K, V, S> FromJs<'js> for HashMap<K, V, S>
where
    K: FromStr + Eq + Hash,
    K::Err: Display,
    V: FromJs<'js>,
    S: BuildHasher + Default,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        map_from_object(ctx, value)
    }
}

impl<'js, K, V> FromJs<'js> for BTreeMap<K, V>
where
    K: FromStr + Ord,
    K::Err: Display,
    V: FromJs<'js>,
{
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        map_from_object(ctx, value)
    }
}

macro_rules! tuple_impls {
    ($(($($name:ident),+) ($len:expr) [$($idx:tt),+])+) => {
        $(
            impl<'js, $($name: IntoJs<'js>),+> IntoJs<'js> for ($($name,)+) {
                #[allow(non_snake_case)]
                fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
                    let array = ctx.array();
                    let ($($name,)+) = self;
                    $(array.push($name)?;)+
                    Ok(array.into_value())
                }
            }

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

tuple_impls! {
    (A) (1) [0]
    (A, B) (2) [0, 1]
    (A, B, C) (3) [0, 1, 2]
    (A, B, C, D) (4) [0, 1, 2, 3]
    (A, B, C, D, E) (5) [0, 1, 2, 3, 4]
    (A, B, C, D, E, F) (6) [0, 1, 2, 3, 4, 5]
    (A, B, C, D, E, F, G) (7) [0, 1, 2, 3, 4, 5, 6]
    (A, B, C, D, E, F, G, H) (8) [0, 1, 2, 3, 4, 5, 6, 7]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Runtime;

    #[derive(Debug, PartialEq)]
    struct Point {
        x: i32,
        y: i32,
    }

    impl<'js> IntoJs<'js> for Point {
        fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
            let object = ctx.object();
            object.set("x", self.x)?;
            object.set("y", self.y)?;
            Ok(object.into_value())
        }
    }

    impl<'js> FromJs<'js> for Point {
        fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
            let object = Object::from_js(ctx, value)?;
            Ok(Self {
                x: object.get("x")?,
                y: object.get("y")?,
            })
        }
    }

    #[test]
    fn primitives_roundtrip_and_report_errors() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let number = 42i64.into_js(&ctx).expect("number");
            assert_eq!(number.get::<i64>().expect("i64"), 42);
            let text = "hello".into_js(&ctx).expect("string");
            assert_eq!(text.get::<String>().expect("String"), "hello");

            assert!(ctx.eval::<i32, _>("'not a number'").is_err());
            assert!(ctx.eval::<u8, _>("256").is_err());
            assert!(ctx.eval::<i32, _>("1.5").is_err());
        });
    }

    #[test]
    fn collections_and_tuples_roundtrip() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let list = vec![1i32, 2, 3];
            let value = list.clone().into_js(&ctx).expect("vec");
            assert_eq!(value.get::<Vec<i32>>().expect("Vec"), list);

            let map = HashMap::from([("a".to_string(), 1i32), ("b".to_string(), 2i32)]);
            let value = map.clone().into_js(&ctx).expect("map");
            assert_eq!(value.get::<HashMap<String, i32>>().expect("HashMap"), map);

            let evaluated: HashMap<String, i32> =
                ctx.eval("({ one: 1, two: 2 })").expect("eval map");
            assert_eq!(evaluated.get("one"), Some(&1));
            assert_eq!(evaluated.get("two"), Some(&2));

            let tuple = (1i32, "two".to_string(), Some(3i32));
            let value = tuple.clone().into_js(&ctx).expect("tuple");
            assert_eq!(
                value.get::<(i32, String, Option<i32>)>().expect("tuple"),
                tuple
            );
            let evaluated: (i32, String, Option<i32>) =
                ctx.eval("[1, 'two', null]").expect("eval tuple");
            assert_eq!(evaluated, (1, "two".to_string(), None));

            let array = [1i32, 2, 3];
            let value = array.into_js(&ctx).expect("array");
            assert_eq!(value.get::<[i32; 3]>().expect("fixed array"), array);
        });
    }

    #[test]
    fn custom_structs_convert_in_both_directions() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let point = Point { x: 3, y: 4 };
            let value = point.into_js(&ctx).expect("into_js");
            assert_eq!(
                value.get::<Point>().expect("Value::get"),
                Point { x: 3, y: 4 }
            );

            let object = value.as_object().expect("object");
            assert_eq!(object.get::<i32>("x").expect("x"), 3);
            assert_eq!(object.get::<i32>("y").expect("y"), 4);

            let evaluated: Point = ctx.eval("({ x: 7, y: 8 })").expect("eval point");
            assert_eq!(evaluated, Point { x: 7, y: 8 });

            let globals = ctx.globals();
            globals
                .set("point", Point { x: 1, y: 2 })
                .expect("set global");
            let x: i32 = ctx.eval("point.x").expect("point.x");
            assert_eq!(x, 1);
        });
    }

    #[test]
    fn object_and_array_helpers_use_conversions() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let array = ctx.array();
            array.push(1i32).expect("push int");
            array.push("two").expect("push string");
            assert_eq!(array.len(), 2);
            assert_eq!(array.get::<i32>(0).expect("int"), 1);
            assert_eq!(array.get::<String>(1).expect("string"), "two");

            let object = ctx.object();
            object.set("n", 5u32).expect("set u32");
            object.set("label", "ok").expect("set str");
            assert_eq!(object.get::<u32>("n").expect("get u32"), 5);
            assert_eq!(object.get::<String>("label").expect("get string"), "ok");

            let value = ctx.value(vec![1i32, 2]).expect("ctx.value");
            assert_eq!(value.get::<Vec<i32>>().expect("value Vec"), vec![1, 2]);
        });
    }
}
