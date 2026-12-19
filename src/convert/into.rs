//! [`IntoJs`] implementations for standard Rust types.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, LinkedList, VecDeque};
use std::hash::BuildHasher;
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;

use super::{IntoAtom, IntoJs, IteratorJs, List, value};
use crate::api::{Array, Ctx, Function, Object, Value};
use crate::runtime::{Error, Result};
use crate::value::JsValue;
fn raw_object<'js>(ctx: &Ctx<'js>, object: crate::object::Object) -> Value<'js> {
    value(ctx, JsValue::Object(object.into_ref()))
}

fn array_from_iter<'js, T, I>(ctx: &Ctx<'js>, iter: I) -> Result<Value<'js>>
where
    T: IntoJs<'js>,
    I: IntoIterator<Item = T>,
{
    let array: Array<'js> = iter.into_iter().collect_js(ctx)?;
    Ok(array.into_value())
}

fn map_into_object<'js, K, V, I>(ctx: &Ctx<'js>, iter: I) -> Result<Value<'js>>
where
    K: IntoAtom<'js>,
    V: IntoJs<'js>,
    I: IntoIterator<Item = (K, V)>,
{
    let object: Object<'js> = iter.into_iter().collect_js(ctx)?;
    Ok(object.into_value())
}

impl<'js> IntoJs<'js> for JsValue {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, self))
    }
}

impl<'js> IntoJs<'js> for &JsValue {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, self.clone()))
    }
}

impl<'js> IntoJs<'js> for Value<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self)
    }
}

impl<'js> IntoJs<'js> for &Value<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.clone())
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for List<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.0.into_js(ctx)
    }
}

impl<'js> IntoJs<'js> for () {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, JsValue::Undefined))
    }
}

impl<'js> IntoJs<'js> for &() {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, JsValue::Undefined))
    }
}

impl<'js> IntoJs<'js> for bool {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, JsValue::Bool(self)))
    }
}

impl<'js> IntoJs<'js> for &bool {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        (*self).into_js(ctx)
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

            impl<'js> IntoJs<'js> for &$type {
                fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
                    (*self).into_js(ctx)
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

impl<'js> IntoJs<'js> for &char {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        (*self).into_js(ctx)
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

impl<'js> IntoJs<'js> for &String {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(value(ctx, JsValue::string(self.as_str())))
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

impl<'js> IntoJs<'js> for &Object<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.clone().into_value())
    }
}

impl<'js> IntoJs<'js> for &Array<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.clone().into_value())
    }
}

impl<'js> IntoJs<'js> for &Function<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.clone().into_value())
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

impl<'js, T> IntoJs<'js> for &Option<T>
where
    for<'a> &'a T: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        match self {
            Some(value) => value.into_js(ctx),
            None => Ok(value(ctx, JsValue::Undefined)),
        }
    }
}

impl<'js, T, E> IntoJs<'js> for std::result::Result<T, E>
where
    T: IntoJs<'js>,
    E: Into<Error>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        match self {
            Ok(value) => value.into_js(ctx),
            Err(error) => Err(error.into()),
        }
    }
}

impl<'js, T, E> IntoJs<'js> for &std::result::Result<T, E>
where
    for<'a> &'a T: IntoJs<'js>,
    E: std::fmt::Display,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        match self {
            Ok(value) => value.into_js(ctx),
            Err(error) => Err(Error::message(error.to_string())),
        }
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for Box<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        (*self).into_js(ctx)
    }
}

impl<'js, T> IntoJs<'js> for &Box<T>
where
    for<'a> &'a T: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.as_ref().into_js(ctx)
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

impl<'js, T: IntoJs<'js> + Copy> IntoJs<'js> for &Cell<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.get().into_js(ctx)
    }
}

impl<'js, T: IntoJs<'js> + Clone> IntoJs<'js> for RefCell<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.into_inner().into_js(ctx)
    }
}

impl<'js, T> IntoJs<'js> for &RefCell<T>
where
    for<'a> &'a T: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        (&*self.borrow()).into_js(ctx)
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for Mutex<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.into_inner()
            .map_err(|_| Error::message("mutex was poisoned"))?
            .into_js(ctx)
    }
}

impl<'js, T> IntoJs<'js> for &Mutex<T>
where
    for<'a> &'a T: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let guard = self
            .lock()
            .map_err(|_| Error::message("mutex was poisoned"))?;
        (&*guard).into_js(ctx)
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for RwLock<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.into_inner()
            .map_err(|_| Error::message("rwlock was poisoned"))?
            .into_js(ctx)
    }
}

impl<'js, T> IntoJs<'js> for &RwLock<T>
where
    for<'a> &'a T: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let guard = self
            .read()
            .map_err(|_| Error::message("rwlock was poisoned"))?;
        (&*guard).into_js(ctx)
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
        let array: Array<'js> = self.iter().collect_js(ctx)?;
        Ok(array.into_value())
    }
}

impl<'js, K, V, S> IntoJs<'js> for HashMap<K, V, S>
where
    K: IntoAtom<'js>,
    V: IntoJs<'js>,
    S: BuildHasher,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        map_into_object(ctx, self)
    }
}

impl<'js, K, V> IntoJs<'js> for BTreeMap<K, V>
where
    K: IntoAtom<'js>,
    V: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        map_into_object(ctx, self)
    }
}

impl<'js, T: IntoJs<'js>, S: BuildHasher> IntoJs<'js> for hashbrown::HashSet<T, S> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        array_from_iter(ctx, self)
    }
}

impl<'js, T: IntoJs<'js>, S: BuildHasher> IntoJs<'js> for indexmap::IndexSet<T, S> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        array_from_iter(ctx, self)
    }
}

impl<'js, K, V, S> IntoJs<'js> for hashbrown::HashMap<K, V, S>
where
    K: IntoAtom<'js>,
    V: IntoJs<'js>,
    S: BuildHasher,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        map_into_object(ctx, self)
    }
}

impl<'js, K, V, S> IntoJs<'js> for indexmap::IndexMap<K, V, S>
where
    K: IntoAtom<'js>,
    V: IntoJs<'js>,
    S: BuildHasher,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        map_into_object(ctx, self)
    }
}

impl<'js, T> IntoJs<'js> for &Vec<T>
where
    for<'a> &'a T: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let array: Array<'js> = self.iter().collect_js(ctx)?;
        Ok(array.into_value())
    }
}

impl<'js, T> IntoJs<'js> for &VecDeque<T>
where
    for<'a> &'a T: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let array: Array<'js> = self.iter().collect_js(ctx)?;
        Ok(array.into_value())
    }
}

impl<'js, T> IntoJs<'js> for &LinkedList<T>
where
    for<'a> &'a T: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let array: Array<'js> = self.iter().collect_js(ctx)?;
        Ok(array.into_value())
    }
}

impl<'js, T, S> IntoJs<'js> for &HashSet<T, S>
where
    for<'a> &'a T: IntoJs<'js>,
    S: BuildHasher,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let array: Array<'js> = self.iter().collect_js(ctx)?;
        Ok(array.into_value())
    }
}

impl<'js, T> IntoJs<'js> for &BTreeSet<T>
where
    for<'a> &'a T: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let array: Array<'js> = self.iter().collect_js(ctx)?;
        Ok(array.into_value())
    }
}

impl<'js, T, S> IntoJs<'js> for &hashbrown::HashSet<T, S>
where
    for<'a> &'a T: IntoJs<'js>,
    S: BuildHasher,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let array: Array<'js> = self.iter().collect_js(ctx)?;
        Ok(array.into_value())
    }
}

impl<'js, T, S> IntoJs<'js> for &indexmap::IndexSet<T, S>
where
    for<'a> &'a T: IntoJs<'js>,
    S: BuildHasher,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let array: Array<'js> = self.iter().collect_js(ctx)?;
        Ok(array.into_value())
    }
}

impl<'js, K, V, S> IntoJs<'js> for &HashMap<K, V, S>
where
    for<'a> &'a K: IntoAtom<'js>,
    for<'a> &'a V: IntoJs<'js>,
    S: BuildHasher,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let object: Object<'js> = self.iter().collect_js(ctx)?;
        Ok(object.into_value())
    }
}

impl<'js, K, V> IntoJs<'js> for &BTreeMap<K, V>
where
    for<'a> &'a K: IntoAtom<'js>,
    for<'a> &'a V: IntoJs<'js>,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let object: Object<'js> = self.iter().collect_js(ctx)?;
        Ok(object.into_value())
    }
}

impl<'js, K, V, S> IntoJs<'js> for &hashbrown::HashMap<K, V, S>
where
    for<'a> &'a K: IntoAtom<'js>,
    for<'a> &'a V: IntoJs<'js>,
    S: BuildHasher,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let object: Object<'js> = self.iter().collect_js(ctx)?;
        Ok(object.into_value())
    }
}

impl<'js, K, V, S> IntoJs<'js> for &indexmap::IndexMap<K, V, S>
where
    for<'a> &'a K: IntoAtom<'js>,
    for<'a> &'a V: IntoJs<'js>,
    S: BuildHasher,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let object: Object<'js> = self.iter().collect_js(ctx)?;
        Ok(object.into_value())
    }
}

impl<'js> IntoJs<'js> for SystemTime {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let millis = match self.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(duration) => {
                let millis = duration.as_millis();
                if millis > i64::MAX as u128 {
                    return Err(Error::message("SystemTime timestamp is too large"));
                }
                millis as i64
            }
            Err(error) => {
                let millis = error.duration().as_millis();
                if millis > (i64::MAX as u128) + 1 {
                    return Err(Error::message("SystemTime timestamp is too small"));
                }
                if millis == (i64::MAX as u128) + 1 {
                    i64::MIN
                } else {
                    -(millis as i64)
                }
            }
        };
        let date: Function<'js> = ctx.globals().get("Date")?;
        date.construct((millis,))
    }
}
macro_rules! tuple_into_impls {
    ($(($($name:ident),+))+) => {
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
        )+
    };
}

tuple_into_impls! {
    (A)
    (A, B)
    (A, B, C)
    (A, B, C, D)
    (A, B, C, D, E)
    (A, B, C, D, E, F)
    (A, B, C, D, E, F, G)
    (A, B, C, D, E, F, G, H)
    (A, B, C, D, E, F, G, H, I)
    (A, B, C, D, E, F, G, H, I, J)
    (A, B, C, D, E, F, G, H, I, J, K)
    (A, B, C, D, E, F, G, H, I, J, K, L)
    (A, B, C, D, E, F, G, H, I, J, K, L, M)
    (A, B, C, D, E, F, G, H, I, J, K, L, M, N)
    (A, B, C, D, E, F, G, H, I, J, K, L, M, N, O)
    (A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P)
}
