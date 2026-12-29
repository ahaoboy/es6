//! Public `BigInt` handle mirroring rquickjs.

use std::fmt;
use std::hash::{Hash, Hasher};

use crate::api::{Ctx, Value};
use crate::bigint::BigInt as RawBigInt;
use crate::convert::{FromJs, IntoJs};
use crate::object::ObjectKind;
use crate::runtime::{Error, Result};
use crate::value::JsValue;

/// Rust representation of a JavaScript BigInt.
#[derive(Clone)]
pub struct BigInt<'js>(pub(crate) Value<'js>);

impl<'js> BigInt<'js> {
    pub fn from_i64(ctx: Ctx<'js>, value: i64) -> Result<Self> {
        Ok(Self(Value {
            raw: JsValue::BigInt(RawBigInt::from_i64(value)),
            ctx,
        }))
    }

    pub fn from_u64(ctx: Ctx<'js>, value: u64) -> Result<Self> {
        Ok(Self(Value {
            raw: JsValue::BigInt(RawBigInt::from_u64(value)),
            ctx,
        }))
    }

    pub fn to_i64(self) -> Result<i64> {
        match self.raw_bigint() {
            Some(value) => Ok(value.to_i64()),
            None => Err(Error::message("value is not a BigInt")),
        }
    }

    pub fn to_u64(self) -> Result<u64> {
        match self.raw_bigint() {
            Some(value) => Ok(value.to_u64()),
            None => Err(Error::message("value is not a BigInt")),
        }
    }

    pub fn to_string_radix(&self, radix: u32) -> Result<String> {
        if !(2..=36).contains(&radix) {
            return Err(Error::message("radix must be between 2 and 36"));
        }
        match self.raw_bigint() {
            Some(value) => Ok(value.to_string_radix(radix)),
            None => Err(Error::message("value is not a BigInt")),
        }
    }

    fn raw_bigint(&self) -> Option<RawBigInt> {
        match &self.0.raw {
            JsValue::BigInt(value) => Some(value.clone()),
            JsValue::Object(object) => match &object.borrow().kind {
                ObjectKind::BoxedBigInt(value) => Some(value.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn from_value(value: Value<'js>) -> Result<Self> {
        let valid = match &value.raw {
            JsValue::BigInt(_) => true,
            JsValue::Object(object) => {
                matches!(object.borrow().kind, ObjectKind::BoxedBigInt(_))
            }
            _ => false,
        };
        valid
            .then_some(Self(value))
            .ok_or_else(|| Error::message("cannot convert value to BigInt"))
    }

    pub fn as_value(&self) -> &Value<'js> {
        &self.0
    }

    pub fn into_value(self) -> Value<'js> {
        self.0
    }

    pub fn as_raw(&self) -> Option<RawBigInt> {
        self.raw_bigint()
    }
}

impl fmt::Debug for BigInt<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.raw_bigint() {
            Some(value) => write!(formatter, "{value}n"),
            None => write!(formatter, "{:?}", self.0.raw),
        }
    }
}

impl fmt::Display for BigInt<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.raw_bigint() {
            Some(value) => write!(formatter, "{value}"),
            None => Ok(()),
        }
    }
}

impl PartialEq for BigInt<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self.raw_bigint(), other.raw_bigint()) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for BigInt<'_> {}

impl Hash for BigInt<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self.raw_bigint() {
            Some(value) => value.hash(state),
            None => 0u8.hash(state),
        }
    }
}

impl<'js> FromJs<'js> for BigInt<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Self::from_value(value)
    }
}

impl<'js> IntoJs<'js> for BigInt<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.0)
    }
}

impl<'js> Value<'js> {
    pub fn is_bigint(&self) -> bool {
        match &self.raw {
            JsValue::BigInt(_) => true,
            JsValue::Object(object) => {
                matches!(object.borrow().kind, ObjectKind::BoxedBigInt(_))
            }
            _ => false,
        }
    }

    pub fn as_bigint(&self) -> Option<BigInt<'js>> {
        BigInt::from_value(self.clone()).ok()
    }

    pub fn into_bigint(self) -> Option<BigInt<'js>> {
        BigInt::from_value(self).ok()
    }

    pub fn is_big_int(&self) -> bool {
        self.is_bigint()
    }

    pub fn as_big_int(&self) -> Option<BigInt<'js>> {
        self.as_bigint()
    }

    pub fn into_big_int(self) -> Option<BigInt<'js>> {
        self.into_bigint()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{Context, Runtime};

    #[test]
    fn bigint_api() {
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let s: BigInt = ctx.eval(format!("{}n", i64::MAX)).unwrap();
            assert_eq!(s.to_i64().unwrap(), i64::MAX);
            let bigint = BigInt::from_i64(ctx, -1234567890123).unwrap();
            ctx.globals().set("b", bigint).unwrap();
            assert!(ctx.eval::<bool, _>("b === -1234567890123n").unwrap());
            let s = BigInt::from_u64(ctx, u64::MAX).unwrap();
            assert_eq!(s.to_u64().unwrap(), u64::MAX);
            let v: crate::Value = ctx.eval("typeof 10n").unwrap();
            assert_eq!(v.as_string().unwrap(), "bigint");
        });
    }

    #[test]
    fn bigint_javascript_semantics() {
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let ok: bool = ctx
                .eval(
                    r#"
                    (1n + 2n === 3n) &&
                    (10n ** 20n === 100000000000000000000n) &&
                    (-7n / 2n === -3n) && (-7n % 2n === -1n) &&
                    ((1n << 100n) >> 98n === 4n) &&
                    ((255n & 15n) === 15n) &&
                    ((-1n & 255n) === 255n) &&
                    ((-5n ^ 3n) === -8n) &&
                    ((-1n | 0n) === -1n) &&
                    ((~1n) === -2n) &&
                    (BigInt('0x10') === 16n) &&
                    (BigInt.asUintN(8, -1n) === 255n) &&
                    (BigInt.asIntN(8, 255n) === -1n) &&
                    (1n == 1) && (1n === 1n) && (1n < 2) && (2n > 1.5) &&
                    (Number(123n) === 123) && ((123n).toString(16) === '7b')
                    "#,
                )
                .unwrap();
            assert!(ok);
            for source in ["1n + 1", "1n / 0n", "JSON.stringify(1n)"] {
                let failed: bool = ctx
                    .eval(format!("(() => {{ try {{ {source}; }} catch (e) {{ return true; }} return false; }})()"))
                    .unwrap();
                assert!(failed, "expected throw for {source}");
            }
        });
    }
}
