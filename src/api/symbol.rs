//! Public `Symbol` and `Atom` handles mirroring rquickjs.

use std::fmt;
use std::hash::{Hash, Hasher};

use crate::api::{Ctx, Value};
use crate::convert::{FromAtom, FromJs, IntoAtom, IntoJs};
use crate::object::PropKey;
use crate::runtime::{Error, Result};
use crate::value::JsValue;

/// Rust representation of a JavaScript symbol.
#[derive(Clone)]
pub struct Symbol<'js>(pub(crate) Value<'js>);

impl<'js> Symbol<'js> {
    fn id(&self) -> Result<u32> {
        match self.0.raw {
            JsValue::Symbol(id) => Ok(id),
            _ => Err(Error::message("value is not a symbol")),
        }
    }

    /// Create a new unique local symbol without a description (`Symbol()`).
    pub fn new(ctx: Ctx<'js>) -> Result<Self> {
        let raw = ctx.with_realm(|realm| realm.symbol_without_description());
        Ok(Self(Value { raw, ctx }))
    }

    /// Create a new unique local symbol with a description.
    pub fn with_description(
        ctx: Ctx<'js>,
        description: impl Into<Vec<u8>>,
    ) -> Result<Self> {
        let description = decode_description(description.into())?;
        let raw = ctx.with_realm(|realm| realm.symbol(&description));
        Ok(Self(Value { raw, ctx }))
    }

    /// Create or retrieve a global symbol (`Symbol.for(key)`).
    pub fn new_global(ctx: Ctx<'js>, description: impl Into<Vec<u8>>) -> Result<Self> {
        let key = decode_description(description.into())?;
        let raw = ctx.with_realm(|realm| {
            if let Some(id) = realm.symbol_registry.get(&key) {
                return JsValue::Symbol(*id);
            }
            let id = realm.next_symbol(&key);
            realm.symbol_registry.insert(key.clone(), id);
            JsValue::Symbol(id)
        });
        Ok(Self(Value { raw, ctx }))
    }

    /// Get the symbol description as a JavaScript value (undefined when the
    /// symbol has no description).
    pub fn description(&self) -> Result<Value<'js>> {
        let id = self.id()?;
        let raw = self.0.ctx.with_realm(|realm| {
            match realm.symbol_description_opt(id) {
                Some(description) => JsValue::string(description.to_string()),
                None => JsValue::Undefined,
            }
        });
        Ok(Value {
            raw,
            ctx: self.0.ctx,
        })
    }

    /// Convert the symbol into a property-key atom.
    pub fn as_atom(&self) -> Atom<'js> {
        match self.0.raw {
            JsValue::Symbol(id) => Atom {
                key: PropKey::Symbol(id),
                ctx: self.0.ctx,
            },
            _ => Atom {
                key: PropKey::from(""),
                ctx: self.0.ctx,
            },
        }
    }

    pub fn from_value(value: Value<'js>) -> Result<Self> {
        if matches!(value.raw, JsValue::Symbol(_)) {
            Ok(Self(value))
        } else {
            Err(Error::message("cannot convert value to Symbol"))
        }
    }

    pub fn as_value(&self) -> &Value<'js> {
        &self.0
    }

    pub fn into_value(self) -> Value<'js> {
        self.0
    }

    fn well_known(ctx: Ctx<'js>, name: &'static str) -> Self {
        let raw = ctx.with_realm(|realm| JsValue::Symbol(realm.well_known_symbol(name)));
        Self(Value { raw, ctx })
    }

    pub fn to_primitive(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "toPrimitive")
    }
    pub fn iterator(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "iterator")
    }
    pub fn r#match(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "match")
    }
    pub fn match_all(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "matchAll")
    }
    pub fn replace(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "replace")
    }
    pub fn search(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "search")
    }
    pub fn split(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "split")
    }
    pub fn has_instance(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "hasInstance")
    }
    pub fn species(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "species")
    }
    pub fn unscopables(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "unscopables")
    }
    pub fn async_iterator(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "asyncIterator")
    }
    pub fn to_string_tag(ctx: Ctx<'js>) -> Self {
        Self::well_known(ctx, "toStringTag")
    }
}

impl fmt::Debug for Symbol<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0.raw {
            JsValue::Symbol(id) => {
                let description =
                    self.0.ctx.with_realm(|realm| realm.symbol_description(*id));
                if description.is_empty() {
                    write!(formatter, "Symbol()")
                } else {
                    write!(formatter, "Symbol({description})")
                }
            }
            value => write!(formatter, "{value:?}"),
        }
    }
}

impl fmt::Display for Symbol<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0.raw {
            JsValue::Symbol(id) => {
                let description =
                    self.0.ctx.with_realm(|realm| realm.symbol_description(*id));
                if description.is_empty() {
                    formatter.write_str("Symbol()")
                } else {
                    write!(formatter, "Symbol({description})")
                }
            }
            _ => formatter.write_str(""),
        }
    }
}

impl PartialEq for Symbol<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0.raw, &other.0.raw) {
            (JsValue::Symbol(a), JsValue::Symbol(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Symbol<'_> {}

impl Hash for Symbol<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self.0.raw {
            JsValue::Symbol(id) => id.hash(state),
            _ => 0u32.hash(state),
        }
    }
}

impl<'js> FromJs<'js> for Symbol<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Self::from_value(value)
    }
}

impl<'js> IntoJs<'js> for Symbol<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.0)
    }
}

impl<'js> IntoAtom<'js> for Symbol<'js> {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        match self.0.raw {
            JsValue::Symbol(id) => Ok(PropKey::Symbol(id)),
            _ => Err(Error::message("value is not a symbol")),
        }
    }
}

impl<'js> IntoAtom<'js> for &Symbol<'js> {
    fn into_atom(self, ctx: &Ctx<'js>) -> Result<PropKey> {
        self.clone().into_atom(ctx)
    }
}

impl<'js> FromAtom<'js> for Symbol<'js> {
    fn from_atom(ctx: &Ctx<'js>, atom: PropKey) -> Result<Self> {
        match atom {
            PropKey::Symbol(id) => Ok(Self(Value {
                raw: JsValue::Symbol(id),
                ctx: *ctx,
            })),
            _ => Err(Error::message("atom is not a symbol")),
        }
    }
}

fn decode_description(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| Error::message("symbol description is not valid UTF-8"))
}

/// Symbol-keyed property atom handle.
#[derive(Clone)]
pub struct Atom<'js> {
    pub(crate) key: PropKey,
    pub(crate) ctx: Ctx<'js>,
}

impl fmt::Display for Atom<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.key {
            PropKey::Str(text) => formatter.write_str(text.as_str()),
            PropKey::Index(index) => write!(formatter, "{index}"),
            PropKey::Symbol(id) => {
                let description = self.ctx.with_realm(|realm| realm.symbol_description(*id));
                if description.is_empty() {
                    formatter.write_str("Symbol()")
                } else {
                    write!(formatter, "Symbol({description})")
                }
            }
        }
    }
}

impl fmt::Debug for Atom<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

impl<'js> FromAtom<'js> for Atom<'js> {
    fn from_atom(ctx: &Ctx<'js>, atom: PropKey) -> Result<Self> {
        Ok(Self { key: atom, ctx: *ctx })
    }
}

impl<'js> IntoAtom<'js> for Atom<'js> {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(self.key)
    }
}

impl<'js> IntoAtom<'js> for &Atom<'js> {
    fn into_atom(self, _ctx: &Ctx<'js>) -> Result<PropKey> {
        Ok(self.key.clone())
    }
}

impl<'js> Value<'js> {
    pub fn is_symbol(&self) -> bool {
        matches!(self.raw, JsValue::Symbol(_))
    }

    pub fn as_symbol(&self) -> Option<Symbol<'js>> {
        match self.raw {
            JsValue::Symbol(_) => Some(Symbol(self.clone())),
            _ => None,
        }
    }

    pub fn into_symbol(self) -> Option<Symbol<'js>> {
        match self.raw {
            JsValue::Symbol(_) => Some(Symbol(self)),
            _ => None,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{Context, Runtime};
    use crate::Object;

    #[test]
    fn symbol_api() {
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let s: Symbol = ctx.eval("Symbol('foo bar')").unwrap();
            assert_eq!(s.description().unwrap().as_string().unwrap(), "foo bar");
            let s: Symbol = ctx.eval("Symbol()").unwrap();
            assert!(s.description().unwrap().is_undefined());
            let a = Symbol::with_description(ctx, "same").unwrap();
            let b = Symbol::with_description(ctx, "same").unwrap();
            assert_ne!(a, b);
            let g1 = Symbol::new_global(ctx, "shared").unwrap();
            let g2: Symbol = ctx.eval("Symbol.for('shared')").unwrap();
            assert_eq!(g1, g2);
            let obj = Object::new(ctx).unwrap();
            obj.set(a.as_atom(), 42).unwrap();
            assert_eq!(obj.get::<_, i32>(a.as_atom()).unwrap(), 42);
            let it = Symbol::iterator(ctx);
            assert_eq!(it.description().unwrap().as_string().unwrap(), "Symbol.iterator");
            let empty: Symbol = ctx.eval("Symbol('')").unwrap();
            assert_eq!(empty.description().unwrap().as_string().unwrap(), "");
            assert!(ctx
                .eval::<bool, _>("(() => { const s = Symbol(); return s.description === undefined; })()")
                .unwrap());
            assert!(ctx
                .eval::<bool, _>("(() => { try { new Symbol(); return false; } catch (e) { return e.name === 'TypeError'; } })()")
                .unwrap());
        });
    }
}
