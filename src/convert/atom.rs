//! Property key conversion, equivalent to rquickjs's `IntoAtom`/`FromAtom`.

use super::{FromAtom, IntoAtom, value};
use crate::api::{Ctx, Value};
use crate::object::PropKey;
use crate::runtime::{Error, Result};
use crate::string::JsString;
use crate::value::JsValue;

fn to_property_key(ctx: &Ctx<'_>, raw: JsValue) -> Result<PropKey> {
    ctx.with_realm(|realm| {
        crate::vm::to_property_key(realm, raw).map_err(|value| {
            let message = crate::vm::display_error(realm, value.clone());
            Error::from_value(value, message)
        })
    })
}

fn atom_to_string(atom: &PropKey) -> Result<String> {
    match atom {
        PropKey::Str(text) => Ok(text.to_string()),
        PropKey::Index(index) => Ok(index.to_string()),
        PropKey::Symbol(_) => Err(Error::message("cannot convert a Symbol key to a string")),
    }
}

fn parse_atom<T>(atom: &PropKey, name: &str) -> Result<T>
where
    T: std::str::FromStr,
{
    let text = atom_to_string(atom)?;
    text.parse::<T>()
        .map_err(|_| Error::message(format!("cannot convert property key '{text}' to {name}")))
}

fn atom_value(atom: PropKey) -> JsValue {
    match atom {
        PropKey::Str(text) => JsValue::String(text),
        PropKey::Index(index) => JsValue::string(index.to_string()),
        PropKey::Symbol(id) => JsValue::Symbol(id),
    }
}

impl<'js> IntoAtom<'js> for PropKey {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(self)
    }
}

impl<'js> IntoAtom<'js> for &str {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(PropKey::from(self))
    }
}

impl<'js> IntoAtom<'js> for String {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(PropKey::from(self))
    }
}

impl<'js> IntoAtom<'js> for &String {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(PropKey::from(self.as_str()))
    }
}

impl<'js> IntoAtom<'js> for JsString {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(PropKey::Str(self))
    }
}

impl<'js> IntoAtom<'js> for &JsString {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(PropKey::Str(self.clone()))
    }
}

impl<'js> IntoAtom<'js> for usize {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(PropKey::Index(self))
    }
}

impl<'js> IntoAtom<'js> for &usize {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(PropKey::Index(*self))
    }
}

impl<'js> IntoAtom<'js> for bool {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(PropKey::from(if self { "true" } else { "false" }))
    }
}

impl<'js> IntoAtom<'js> for &bool {
    fn into_atom(self, ctx: &Ctx<'js>) -> Result<PropKey> {
        (*self).into_atom(ctx)
    }
}

macro_rules! into_atom_numbers {
    ($($type:ty),* $(,)?) => {
        $(
            impl<'js> IntoAtom<'js> for $type {
                fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
                    Ok(PropKey::from(self.to_string()))
                }
            }

            impl<'js> IntoAtom<'js> for &$type {
                fn into_atom(self, ctx: &Ctx<'js>) -> Result<PropKey> {
                    (*self).into_atom(ctx)
                }
            }
        )*
    };
}

into_atom_numbers!(i8, i16, i32, i64, isize, u8, u16, u32, u64, f32, f64);

impl<'js> IntoAtom<'js> for Value<'js> {
    fn into_atom(self, ctx: &Ctx<'js>) -> Result<PropKey> {
        to_property_key(ctx, self.raw)
    }
}

impl<'js> IntoAtom<'js> for &Value<'js> {
    fn into_atom(self, ctx: &Ctx<'js>) -> Result<PropKey> {
        to_property_key(ctx, self.raw.clone())
    }
}

impl<'js> IntoAtom<'js> for JsValue {
    fn into_atom(self, ctx: &Ctx<'js>) -> Result<PropKey> {
        to_property_key(ctx, self)
    }
}

impl<'js> FromAtom<'js> for PropKey {
    fn from_atom(_ctx: &Ctx<'js>, atom: PropKey) -> Result<Self> {
        Ok(atom)
    }
}

impl<'js> FromAtom<'js> for String {
    fn from_atom(_ctx: &Ctx<'js>, atom: PropKey) -> Result<Self> {
        atom_to_string(&atom)
    }
}

impl<'js> FromAtom<'js> for JsString {
    fn from_atom(_ctx: &Ctx<'js>, atom: PropKey) -> Result<Self> {
        match atom {
            PropKey::Str(text) => Ok(text),
            PropKey::Index(index) => Ok(JsString::from(index.to_string())),
            PropKey::Symbol(_) => Err(Error::message("cannot convert a Symbol key to a string")),
        }
    }
}

impl<'js> FromAtom<'js> for usize {
    fn from_atom(_ctx: &Ctx<'js>, atom: PropKey) -> Result<Self> {
        match atom {
            PropKey::Index(index) => Ok(index),
            PropKey::Str(_) => parse_atom(&atom, "usize"),
            PropKey::Symbol(_) => Err(Error::message("cannot convert a Symbol key to usize")),
        }
    }
}

impl<'js> FromAtom<'js> for bool {
    fn from_atom(_ctx: &Ctx<'js>, atom: PropKey) -> Result<Self> {
        match atom_to_string(&atom)?.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            text => Err(Error::message(format!(
                "cannot convert property key '{text}' to bool"
            ))),
        }
    }
}

macro_rules! from_atom_numbers {
    ($($type:ty),* $(,)?) => {
        $(
            impl<'js> FromAtom<'js> for $type {
                fn from_atom(_ctx: &Ctx<'js>, atom: PropKey) -> Result<Self> {
                    parse_atom(&atom, stringify!($type))
                }
            }
        )*
    };
}

from_atom_numbers!(i8, i16, i32, i64, isize, u8, u16, u32, u64, f32, f64);

impl<'js> FromAtom<'js> for Value<'js> {
    fn from_atom(ctx: &Ctx<'js>, atom: PropKey) -> Result<Self> {
        Ok(value(ctx, atom_value(atom)))
    }
}

impl<'js> FromAtom<'js> for JsValue {
    fn from_atom(_ctx: &Ctx<'js>, atom: PropKey) -> Result<Self> {
        Ok(atom_value(atom))
    }
}
