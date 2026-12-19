//! Conversion between Rust and JavaScript, mirroring rquickjs.
//!
//! The conversion layer is built around four small traits:
//!
//! - [`IntoJs`] / [`FromJs`] for values
//! - [`IntoAtom`] / [`FromAtom`] for object property keys
//!
//! plus [`IteratorJs`] / [`FromIteratorJs`] for collecting Rust iterators into
//! JavaScript arrays and objects. [`List`] adapts tuples to JavaScript arrays,
//! and [`Coerced`] performs JavaScript-style coercion. Serde support is
//! enabled by default through the `serde` feature and can be disabled with
//! `--no-default-features`.

mod atom;
mod coerce;
mod from;
mod into;
#[cfg(feature = "serde")]
mod serde_de;

#[cfg(feature = "serde")]
pub use serde_de::from_js_value;

use crate::api::{Ctx, Value};
use crate::object::PropKey;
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

/// Convert a Rust value into a JavaScript property key.
pub trait IntoAtom<'js> {
    fn into_atom(self, ctx: &Ctx<'js>) -> Result<PropKey>;
}

/// Convert a JavaScript property key into a Rust value.
pub trait FromAtom<'js>: Sized {
    fn from_atom(ctx: &Ctx<'js>, atom: PropKey) -> Result<Self>;
}

/// Build a JavaScript collection from a Rust iterator.
pub trait FromIteratorJs<'js, A>: Sized {
    type Item;

    fn from_iter_js<T>(ctx: &Ctx<'js>, iter: T) -> Result<Self>
    where
        T: IntoIterator<Item = A>;
}

/// Extension trait adding [`Iterator::collect`]-style conversion.
pub trait IteratorJs<'js, A> {
    fn collect_js<B>(self, ctx: &Ctx<'js>) -> Result<B>
    where
        B: FromIteratorJs<'js, A>;
}

impl<'js, T, A> IteratorJs<'js, A> for T
where
    T: Iterator<Item = A>,
{
    fn collect_js<B>(self, ctx: &Ctx<'js>) -> Result<B>
    where
        B: FromIteratorJs<'js, A>,
    {
        B::from_iter_js(ctx, self)
    }
}

/// Wrapper that forces JavaScript coercion instead of strict conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Coerced<T>(pub T);

/// Helper for converting tuples to and from JavaScript arrays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct List<T>(pub T);

pub(super) fn value<'js>(ctx: &Ctx<'js>, raw: JsValue) -> Value<'js> {
    Value { raw, ctx: *ctx }
}

pub(super) fn type_name(raw: &JsValue) -> &'static str {
    match raw {
        JsValue::Undefined => "undefined",
        JsValue::Null => "null",
        JsValue::Bool(_) => "boolean",
        JsValue::Int(_) | JsValue::Float(_) => "number",
        JsValue::String(_) => "string",
        JsValue::Symbol(_) => "symbol",
        JsValue::BigInt(_) => "bigint",
        JsValue::Object(object) if object.borrow().is_array() => "array",
        JsValue::Object(object) if object.borrow().is_function() => "function",
        JsValue::Object(_) => "object",
    }
}

pub(super) fn type_error(value: &Value<'_>, expected: &str) -> Error {
    Error::message(format!(
        "expected {expected}, found JavaScript {}",
        type_name(&value.raw)
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Object;
    use crate::runtime::Runtime;
    use std::collections::HashMap;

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
            assert_eq!(object.get::<_, i32>("x").expect("x"), 3);
            assert_eq!(object.get::<_, i32>("y").expect("y"), 4);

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
            assert_eq!(object.get::<_, u32>("n").expect("get u32"), 5);
            assert_eq!(object.get::<_, String>("label").expect("get string"), "ok");

            let value = ctx.value(vec![1i32, 2]).expect("ctx.value");
            assert_eq!(value.get::<Vec<i32>>().expect("value Vec"), vec![1, 2]);
        });
    }
}

#[cfg(test)]
mod rqjs_parity_tests {
    use super::*;
    use crate::api::{Array, Object};
    use crate::runtime::Runtime;
    use std::collections::HashMap;

    #[test]
    fn atoms_and_object_iterators() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let object: Object = ctx.eval("({ a: 1, b: 2 })").expect("object");
            assert_eq!(object.len(), 2);
            assert!(!object.is_empty());
            assert_eq!(object.get::<_, i32>("a").expect("get a"), 1);

            object.set(0usize, 10i32).expect("set numeric key");
            assert_eq!(object.get::<_, i32>(0usize).expect("get numeric"), 10);

            let keys: Vec<String> = object
                .keys::<String>()
                .collect::<Result<Vec<_>>>()
                .expect("keys");
            assert_eq!(keys, vec!["0", "a", "b"]);

            let props: HashMap<String, i32> = object
                .props::<String, i32>()
                .collect::<Result<_>>()
                .expect("props");
            assert_eq!(props.get("a"), Some(&1));
            assert_eq!(props.get("b"), Some(&2));

            let values: Vec<i32> = object
                .values::<i32>()
                .collect::<Result<Vec<_>>>()
                .expect("values");
            assert_eq!(values, vec![10, 1, 2]);
        });
    }

    #[test]
    fn collect_js_and_list_roundtrip() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let array: Array = [1i32, 2, 3]
                .into_iter()
                .collect_js(&ctx)
                .expect("collect array");
            assert_eq!(array.len(), 3);
            assert_eq!(array.get::<i32>(2).expect("array index"), 3);

            let object: Object = [("a", 1i32), ("b", 2i32)]
                .into_iter()
                .collect_js(&ctx)
                .expect("collect object");
            assert_eq!(object.get::<_, i32>("b").expect("object b"), 2);

            let list = List((1i32, "two".to_string(), true));
            let value = list.into_js(&ctx).expect("List into_js");
            let back: List<(i32, String, bool)> = value.get().expect("List from_js");
            assert_eq!(back.0, (1, "two".to_string(), true));
        });
    }

    #[test]
    fn map_keys_use_atom_conversion() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let map = HashMap::from([(1i32, "one".to_string()), (2i32, "two".to_string())]);
            let value = map.clone().into_js(&ctx).expect("map into_js");
            let back: HashMap<i32, String> = value.get().expect("map from_js");
            assert_eq!(back, map);
        });
    }

    #[test]
    fn coerced_values_follow_javascript_rules() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let number: Coerced<i32> = ctx.eval("'42'").expect("coerced i32");
            assert_eq!(number.0, 42);
            let text: Coerced<String> = ctx.eval("123").expect("coerced string");
            assert_eq!(text.0, "123");
            let flag: Coerced<bool> = ctx.eval("''").expect("coerced bool");
            assert!(!flag.0);
            let float: Coerced<f64> = ctx.eval("'1.5'").expect("coerced f64");
            assert_eq!(float.0, 1.5);
        });
    }
}

#[cfg(test)]
mod rqjs_conversion_tests {
    use super::*;
    use crate::runtime::{Error, Runtime};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::{Mutex, RwLock};
    use std::time::{Duration, SystemTime};

    #[test]
    fn reference_and_result_conversions() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let number = &7i32;
            let value = number.into_js(&ctx).expect("&i32");
            assert_eq!(value.get::<i32>().expect("i32"), 7);

            let text = String::from("hello");
            let value = (&text).into_js(&ctx).expect("&String");
            assert_eq!(value.get::<String>().expect("String"), "hello");

            let option = Some(String::from("optional"));
            let value = (&option).into_js(&ctx).expect("&Option");
            assert_eq!(
                value.get::<Option<String>>().expect("Option"),
                Some("optional".to_string())
            );

            let list = vec![1i32, 2, 3];
            let value = (&list).into_js(&ctx).expect("&Vec");
            assert_eq!(value.get::<Vec<i32>>().expect("Vec"), list);

            let map = HashMap::from([("a".to_string(), 1i32)]);
            let value = (&map).into_js(&ctx).expect("&HashMap");
            assert_eq!(value.get::<HashMap<String, i32>>().expect("map"), map);

            let cell = RefCell::new(5i32);
            let value = (&cell).into_js(&ctx).expect("&RefCell");
            assert_eq!(value.get::<i32>().expect("i32"), 5);

            let mutex = Mutex::new(6i32);
            let value = (&mutex).into_js(&ctx).expect("&Mutex");
            assert_eq!(value.get::<i32>().expect("i32"), 6);

            let lock = RwLock::new(7i32);
            let value = (&lock).into_js(&ctx).expect("&RwLock");
            assert_eq!(value.get::<i32>().expect("i32"), 7);

            let result: std::result::Result<i32, Error> = Ok(42);
            let value = result.into_js(&ctx).expect("Result");
            assert_eq!(value.get::<i32>().expect("i32"), 42);

            let value: Result<i32> = ctx.eval("9").expect("Result from_js");
            assert_eq!(value.expect("ok"), 9);
        });
    }

    #[test]
    fn hashbrown_and_indexmap_conversions() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let mut hb_map = hashbrown::HashMap::new();
            hb_map.insert("a".to_string(), 1i32);
            hb_map.insert("b".to_string(), 2i32);
            let value = hb_map.clone().into_js(&ctx).expect("hashbrown map");
            let back: hashbrown::HashMap<String, i32> = value.get().expect("from hashbrown map");
            assert_eq!(back, hb_map);

            let mut hb_set = hashbrown::HashSet::new();
            hb_set.insert(1i32);
            hb_set.insert(2i32);
            let value = hb_set.clone().into_js(&ctx).expect("hashbrown set");
            let back: hashbrown::HashSet<i32> = value.get().expect("from hashbrown set");
            assert_eq!(back, hb_set);

            let mut index_map = indexmap::IndexMap::new();
            index_map.insert("x".to_string(), 10i32);
            index_map.insert("y".to_string(), 20i32);
            let value = index_map.clone().into_js(&ctx).expect("indexmap map");
            let back: indexmap::IndexMap<String, i32> = value.get().expect("from indexmap map");
            assert_eq!(back, index_map);

            let mut index_set = indexmap::IndexSet::new();
            index_set.insert("a".to_string());
            index_set.insert("b".to_string());
            let value = index_set.clone().into_js(&ctx).expect("indexmap set");
            let back: indexmap::IndexSet<String> = value.get().expect("from indexmap set");
            assert_eq!(back, index_set);
        });
    }

    #[test]
    fn extended_tuples() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let tuple = (1i32, 2i32, 3i32, 4i32, 5i32, 6i32, 7i32, 8i32, 9i32);
            let value = tuple.into_js(&ctx).expect("9-tuple into_js");
            let back: (i32, i32, i32, i32, i32, i32, i32, i32, i32) =
                value.get().expect("9-tuple from_js");
            assert_eq!(back, tuple);
        });
    }

    #[test]
    fn system_time_conversion() {
        let runtime = Runtime::new().expect("runtime");
        runtime.context().with(|ctx| {
            let time = SystemTime::UNIX_EPOCH + Duration::from_millis(1_234_567_890);
            let value = time.into_js(&ctx).expect("SystemTime into_js");
            let back: SystemTime = value.get().expect("SystemTime from_js");
            assert_eq!(back, time);

            let from_js: SystemTime = ctx.eval("new Date(123456789)").expect("Date to SystemTime");
            assert_eq!(
                from_js,
                SystemTime::UNIX_EPOCH + Duration::from_millis(123456789)
            );
        });
    }
}
