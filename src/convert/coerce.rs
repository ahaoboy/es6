//! JavaScript coercion wrappers, equivalent to rquickjs's `Coerced<T>`.

use std::ops::{Deref, DerefMut};

use super::{Coerced, FromJs, IntoJs};
use crate::api::{Ctx, Value};
use crate::runtime::Result;

impl<T> AsRef<T> for Coerced<T> {
    fn as_ref(&self) -> &T {
        &self.0
    }
}

impl<T> AsMut<T> for Coerced<T> {
    fn as_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T> Deref for Coerced<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for Coerced<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for Coerced<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.0.into_js(ctx)
    }
}

impl<'js> FromJs<'js> for Coerced<String> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        ctx.to_string(&value).map(Coerced)
    }
}

impl<'js> FromJs<'js> for Coerced<bool> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(Coerced(crate::vm::to_boolean(&value.raw)))
    }
}

impl<'js> FromJs<'js> for Coerced<i32> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let number = ctx.to_number(&value)?;
        Ok(Coerced(crate::coerce::to_int32(number)))
    }
}

impl<'js> FromJs<'js> for Coerced<i64> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let number = ctx.to_number(&value)?;
        Ok(Coerced(number as i64))
    }
}

impl<'js> FromJs<'js> for Coerced<u64> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let number = ctx.to_number(&value)?;
        Ok(Coerced(if number.is_nan() || number <= 0.0 {
            0
        } else {
            number as u64
        }))
    }
}

impl<'js> FromJs<'js> for Coerced<f64> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        ctx.to_number(&value).map(Coerced)
    }
}
