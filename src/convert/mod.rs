//! Conversion between Rust values and JavaScript values.
//!
//! The design mirrors `rquickjs`: [`IntoJs`] converts a Rust value into a
//! context-bound [`Value`], and [`FromJs`] converts a [`Value`] back into a
//! Rust type. Both directions are fallible and receive the [`Ctx`] so
//! composite values (arrays, objects, functions) are created with the realm's
//! prototypes.
//!
//! Implementations for primitives, strings, options, tuples, references and
//! the standard collections live in the `into` and `from` submodules. Domain
//! types can implement [`IntoJs`] and [`FromJs`] directly, or use the serde
//! helpers in this module via [`crate::Object`] and [`crate::Value`].

mod from;
mod into;
mod serde_de;

pub use serde_de::from_js_value;

use crate::api::{Ctx, Value};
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
