//! Public `Proxy` / `ProxyHandler` facade mirroring rquickjs.
#![allow(unsafe_code)]

use std::fmt;

use std::rc::Rc;

use crate::api::{Ctx, Object, Value};
use crate::convert::{FromJs, IntoJs};
use crate::function::error_to_js;
use crate::object::ObjectKind;
use crate::runtime::{Context, Error, Realm, Result};
use crate::value::{JsResult, JsValue};

/// Rust representation of a JavaScript proxy object.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Proxy<'js>(pub(crate) Object<'js>);

impl<'js> Proxy<'js> {
    pub fn new(
        ctx: Ctx<'js>,
        target: impl IntoJs<'js>,
        handler: ProxyHandler<'js>,
    ) -> Result<Self> {
        let target = target.into_js(&ctx)?;
        let JsValue::Object(target_raw) = &target.raw else {
            return Err(Error::message("Proxy target must be an object"));
        };
        let handler_raw = handler.0.raw.to_ref();
        let target_raw = target_raw.clone();
        let raw = ctx.with_realm(|realm| realm.proxy(target_raw, handler_raw));
        Ok(Self(Object::from_raw(
            ctx,
            crate::object::Object::from_ref(raw),
        )))
    }

    pub fn from_value(value: Value<'js>) -> Result<Self> {
        let object = value
            .as_object()
            .ok_or_else(|| Error::message("value is not a Proxy"))?;
        Self::from_object(object)
    }

    pub fn from_object(object: Object<'js>) -> Result<Self> {
        let raw = object.raw.to_ref();
        if matches!(raw.borrow().kind, ObjectKind::Proxy(_)) {
            Ok(Self(object))
        } else {
            Err(Error::message("value is not a Proxy"))
        }
    }

    pub fn target(&self) -> Result<Object<'js>> {
        let raw = self.0.raw.to_ref();
        let target = {
            let data = raw.borrow();
            match &data.kind {
                ObjectKind::Proxy(proxy) => proxy.target.clone(),
                _ => None,
            }
        };
        target
            .map(|target| {
                Object::from_raw(self.0.ctx, crate::object::Object::from_ref(target))
            })
            .ok_or_else(|| Error::message("Cannot get target of a revoked proxy"))
    }

    pub fn handler(&self) -> Result<Object<'js>> {
        let raw = self.0.raw.to_ref();
        let handler = {
            let data = raw.borrow();
            match &data.kind {
                ObjectKind::Proxy(proxy) => proxy.handler.clone(),
                _ => None,
            }
        };
        handler
            .map(|handler| {
                Object::from_raw(self.0.ctx, crate::object::Object::from_ref(handler))
            })
            .ok_or_else(|| Error::message("Cannot get handler of a revoked proxy"))
    }

    pub fn as_value(&self) -> Value<'js> {
        self.0.clone().into_value()
    }

    pub fn into_value(self) -> Value<'js> {
        self.0.into_value()
    }

    pub fn as_object(&self) -> &Object<'js> {
        &self.0
    }

    pub fn into_object(self) -> Object<'js> {
        self.0
    }
}

impl<'js> FromJs<'js> for Proxy<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Self::from_value(value)
    }
}

impl<'js> IntoJs<'js> for Proxy<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.into_value())
    }
}

impl<'js> Value<'js> {
    pub fn is_proxy(&self) -> bool {
        self.as_object().is_some_and(|object| {
            matches!(object.raw.to_ref().borrow().kind, ObjectKind::Proxy(_))
        })
    }

    pub fn as_proxy(&self) -> Option<Proxy<'js>> {
        Proxy::from_value(self.clone()).ok()
    }

    pub fn into_proxy(self) -> Option<Proxy<'js>> {
        Proxy::from_value(self).ok()
    }
}

/// Helper type for a proxy trap's target argument.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProxyTarget<'js>(pub Object<'js>);

impl<'js> FromJs<'js> for ProxyTarget<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let object =
            Object::from_value(&value).ok_or_else(|| Error::message("expected an object"))?;
        Ok(Self(object))
    }
}

/// Helper type for a proxy trap's property key argument.
#[derive(Debug, Clone)]
pub struct ProxyProperty<'js>(pub Value<'js>);

impl<'js> ProxyProperty<'js> {
    pub fn is_symbol(&self) -> bool {
        self.0.is_symbol()
    }

    pub fn is_string(&self) -> bool {
        self.0.is_string()
    }

    pub fn to_string(&self) -> Result<String> {
        match &self.0.raw {
            JsValue::String(text) => Ok(text.to_string()),
            JsValue::Symbol(id) => Ok(self.0.ctx.with_realm(|realm| {
                realm.symbol_description(*id).to_string()
            })),
            _ => Err(Error::message("property key is not a string or symbol")),
        }
    }
}

impl<'js> FromJs<'js> for ProxyProperty<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(Self(value))
    }
}

/// Helper type for a proxy trap's receiver argument.
#[derive(Debug, Clone)]
pub struct ProxyReceiver<'js>(pub Value<'js>);

impl<'js> FromJs<'js> for ProxyReceiver<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(Self(value))
    }
}

/// Rust representation of a proxy handler object.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProxyHandler<'js>(pub(crate) Object<'js>);

fn arg_value<'js>(ctx: Ctx<'js>, arguments: &[JsValue], index: usize) -> Value<'js> {
    Value {
        raw: arguments.get(index).cloned().unwrap_or(JsValue::Undefined),
        ctx,
    }
}

impl<'js> ProxyHandler<'js> {
    /// Create a new empty proxy handler.
    pub fn new(ctx: Ctx<'js>) -> Result<Self> {
        Ok(Self(ctx.object()))
    }

    /// Create a proxy handler from an existing object.
    pub fn from_object(object: Object<'js>) -> Result<Self> {
        Ok(Self(object))
    }

    fn register_trap<F>(&self, name: &'static str, trap: F) -> Result<()>
    where
        F: Fn(Ctx<'js>, &mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'js,
    {
        type TrapFn<'a> =
            dyn Fn(Ctx<'a>, &mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'a;
        type ErasedTrap =
            dyn Fn(Ctx<'static>, &mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'static;
        let ctx = self.0.ctx;
        let weak = Rc::downgrade(&ctx.context.realm);
        let boxed: Box<TrapFn<'js>> = Box::new(trap);
        // SAFETY: the realm owns the function and its closure for the life of
        // the context; the closure cannot outlive `'js` while the context is
        // alive, matching how `Ctx::spawn` erases its task lifetime.
        let erased: Box<ErasedTrap> =
            unsafe { std::mem::transmute::<Box<TrapFn<'js>>, Box<ErasedTrap>>(boxed) };
        let function = ctx.with_realm(move |realm| {
            realm.native_function(name, 0, move |realm, this, arguments| {
                let Some(realm_handle) = weak.upgrade() else {
                    return Err(JsValue::string("runtime context has been dropped"));
                };
                let context = Context {
                    realm: realm_handle,
                };
                let call_ctx = Ctx::with_realm_ptr(&context, realm);
                // SAFETY: `context` owns the realm handle for the duration of
                // this call and the callback only uses it synchronously.
                let call_ctx: Ctx<'static> = unsafe { std::mem::transmute(call_ctx) };
                erased(call_ctx, realm, this, arguments)
            })
        });
        self.0.set(name, function)?;
        Ok(())
    }

    pub fn set_getter<F, V>(&self, get: F) -> Result<()>
    where
        F: Fn(ProxyTarget<'js>, ProxyProperty<'js>, ProxyReceiver<'js>) -> Result<V> + 'js,
        V: IntoJs<'js> + 'js,
    {
        self.register_trap("get", move |ctx, _realm, _this, arguments| {
            let target = ProxyTarget::from_js(&ctx, arg_value(ctx, arguments, 0))
                .map_err(error_to_js)?;
            let property = ProxyProperty::from_js(&ctx, arg_value(ctx, arguments, 1))
                .map_err(error_to_js)?;
            let receiver = ProxyReceiver::from_js(&ctx, arg_value(ctx, arguments, 2))
                .map_err(error_to_js)?;
            let value = get(target, property, receiver).map_err(error_to_js)?;
            value
                .into_js(&ctx)
                .map(|value| value.raw)
                .map_err(error_to_js)
        })
    }

    pub fn with_getter<F, V>(self, get: F) -> Result<Self>
    where
        F: Fn(ProxyTarget<'js>, ProxyProperty<'js>, ProxyReceiver<'js>) -> Result<V> + 'js,
        V: IntoJs<'js> + 'js,
    {
        self.set_getter(get)?;
        Ok(self)
    }

    pub fn set_setter<F>(&self, set: F) -> Result<()>
    where
        F: Fn(
                ProxyTarget<'js>,
                ProxyProperty<'js>,
                Value<'js>,
                ProxyReceiver<'js>,
            ) -> Result<bool>
            + 'js,
    {
        self.register_trap("set", move |ctx, _realm, _this, arguments| {
            let target = ProxyTarget::from_js(&ctx, arg_value(ctx, arguments, 0))
                .map_err(error_to_js)?;
            let property = ProxyProperty::from_js(&ctx, arg_value(ctx, arguments, 1))
                .map_err(error_to_js)?;
            let value = arg_value(ctx, arguments, 2);
            let receiver = ProxyReceiver::from_js(&ctx, arg_value(ctx, arguments, 3))
                .map_err(error_to_js)?;
            let result = set(target, property, value, receiver).map_err(error_to_js)?;
            Ok(JsValue::Bool(result))
        })
    }

    pub fn with_setter<F>(self, set: F) -> Result<Self>
    where
        F: Fn(
                ProxyTarget<'js>,
                ProxyProperty<'js>,
                Value<'js>,
                ProxyReceiver<'js>,
            ) -> Result<bool>
            + 'js,
    {
        self.set_setter(set)?;
        Ok(self)
    }

    pub fn set_has<F>(&self, has: F) -> Result<()>
    where
        F: Fn(ProxyTarget<'js>, ProxyProperty<'js>) -> Result<bool> + 'js,
    {
        self.register_trap("has", move |ctx, _realm, _this, arguments| {
            let target = ProxyTarget::from_js(&ctx, arg_value(ctx, arguments, 0))
                .map_err(error_to_js)?;
            let property = ProxyProperty::from_js(&ctx, arg_value(ctx, arguments, 1))
                .map_err(error_to_js)?;
            let result = has(target, property).map_err(error_to_js)?;
            Ok(JsValue::Bool(result))
        })
    }

    pub fn with_has<F>(self, has: F) -> Result<Self>
    where
        F: Fn(ProxyTarget<'js>, ProxyProperty<'js>) -> Result<bool> + 'js,
    {
        self.set_has(has)?;
        Ok(self)
    }

    pub fn set_delete<F>(&self, delete: F) -> Result<()>
    where
        F: Fn(ProxyTarget<'js>, ProxyProperty<'js>) -> Result<bool> + 'js,
    {
        self.register_trap("deleteProperty", move |ctx, _realm, _this, arguments| {
            let target = ProxyTarget::from_js(&ctx, arg_value(ctx, arguments, 0))
                .map_err(error_to_js)?;
            let property = ProxyProperty::from_js(&ctx, arg_value(ctx, arguments, 1))
                .map_err(error_to_js)?;
            let result = delete(target, property).map_err(error_to_js)?;
            Ok(JsValue::Bool(result))
        })
    }

    pub fn with_delete<F>(self, delete: F) -> Result<Self>
    where
        F: Fn(ProxyTarget<'js>, ProxyProperty<'js>) -> Result<bool> + 'js,
    {
        self.set_delete(delete)?;
        Ok(self)
    }

    pub fn set_apply<F, V>(&self, apply: F) -> Result<()>
    where
        F: Fn(ProxyTarget<'js>, Value<'js>, Vec<Value<'js>>) -> Result<V> + 'js,
        V: IntoJs<'js> + 'js,
    {
        self.register_trap("apply", move |ctx, _realm, _this, arguments| {
            let target = ProxyTarget::from_js(&ctx, arg_value(ctx, arguments, 0))
                .map_err(error_to_js)?;
            let this = arg_value(ctx, arguments, 1);
            let mut values = Vec::new();
            if let Some(JsValue::Object(_)) = arguments.get(2) {
                crate::api::Array::from_value(&arg_value(ctx, arguments, 2))
                    .map(|array| {
                        values = array
                            .iter::<Value<'js>>()
                            .filter_map(std::result::Result::ok)
                            .collect();
                    })
                    .unwrap_or(());
            }
            let result = apply(target, this, values).map_err(error_to_js)?;
            result
                .into_js(&ctx)
                .map(|value| value.raw)
                .map_err(error_to_js)
        })
    }

    pub fn with_apply<F, V>(self, apply: F) -> Result<Self>
    where
        F: Fn(ProxyTarget<'js>, Value<'js>, Vec<Value<'js>>) -> Result<V> + 'js,
        V: IntoJs<'js> + 'js,
    {
        self.set_apply(apply)?;
        Ok(self)
    }

    pub fn set_construct<F, V>(&self, construct: F) -> Result<()>
    where
        F: Fn(ProxyTarget<'js>, Vec<Value<'js>>) -> Result<V> + 'js,
        V: IntoJs<'js> + 'js,
    {
        self.register_trap("construct", move |ctx, _realm, _this, arguments| {
            let target = ProxyTarget::from_js(&ctx, arg_value(ctx, arguments, 0))
                .map_err(error_to_js)?;
            let mut values = Vec::new();
            if let Some(JsValue::Object(_)) = arguments.get(1)
                && let Some(array) = crate::api::Array::from_value(&arg_value(ctx, arguments, 1))
            {
                values = array
                    .iter::<Value<'js>>()
                    .filter_map(std::result::Result::ok)
                    .collect();
            }
            let result = construct(target, values).map_err(error_to_js)?;
            result
                .into_js(&ctx)
                .map(|value| value.raw)
                .map_err(error_to_js)
        })
    }

    pub fn with_construct<F, V>(self, construct: F) -> Result<Self>
    where
        F: Fn(ProxyTarget<'js>, Vec<Value<'js>>) -> Result<V> + 'js,
        V: IntoJs<'js> + 'js,
    {
        self.set_construct(construct)?;
        Ok(self)
    }

    pub fn as_object(&self) -> &Object<'js> {
        &self.0
    }

    pub fn into_object(self) -> Object<'js> {
        self.0
    }

    pub fn as_value(&self) -> Value<'js> {
        self.0.clone().into_value()
    }

    pub fn into_value(self) -> Value<'js> {
        self.0.into_value()
    }
}

impl<'js> FromJs<'js> for ProxyHandler<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let object = Object::from_value(&value)
            .ok_or_else(|| Error::message("Proxy handler must be an object"))?;
        Ok(Self(object))
    }
}

impl<'js> IntoJs<'js> for ProxyHandler<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.into_value())
    }
}

impl fmt::Display for Proxy<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[object Proxy]")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{Context, Runtime};

    #[test]
    fn proxy_from_javascript_and_rust_handler() {
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let proxy: Proxy = ctx
                .eval("new Proxy({ a: 1 }, { get: () => 2 })")
                .unwrap();
            let target = proxy.target().unwrap();
            let handler = proxy.handler().unwrap();
            assert_eq!(target.get::<_, i32>("a").unwrap(), 1);
            let _: crate::Function = handler.get("get").unwrap();

            let handler = ProxyHandler::new(ctx)
                .unwrap()
                .with_getter(|target, property, _receiver| {
                    if property.to_string().unwrap() == "a" {
                        let value: Value<'_> = target.0.get("a")?;
                        Ok(value)
                    } else {
                        Err(Error::message("missing"))
                    }
                })
                .unwrap()
                .with_setter(|target, property, value: crate::Value, _receiver| {
                    target.0.set(property.to_string()?, value)?;
                    Ok(true)
                })
                .unwrap()
                .with_has(|_target, property| Ok(property.to_string()? == "a"))
                .unwrap()
                .with_delete(|_target, _property| Ok(true))
                .unwrap();
            let target = Object::new(ctx).unwrap();
            target.set("a", 7).unwrap();
            let proxy = Proxy::new(ctx, target, handler).unwrap();
            ctx.globals().set("proxy", proxy).unwrap();
            assert_eq!(ctx.eval::<i32, _>("proxy.a").unwrap(), 7);
            assert!(ctx.eval::<bool, _>("'a' in proxy").unwrap());
            assert_eq!(ctx.eval::<i32, _>("proxy.a = 9; proxy.a").unwrap(), 9);
        });
    }

    #[test]
    fn proxy_javascript_traps() {
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let value: i32 = ctx
                .eval(
                    r#"
                    const log = [];
                    const target = { a: 1 };
                    const p = new Proxy(target, {
                        get(t, k, r) { return k === 'magic' ? 42 : t[k]; },
                        set(t, k, v) { t[k] = v * 2; return true; },
                        has(t, k) { return k === 'magic' || k in t; },
                        deleteProperty(t, k) { delete t[k]; return true; },
                        ownKeys() { return ['a', 'b']; },
                        getOwnPropertyDescriptor(t, k) {
                            return k === 'b'
                                ? { value: 9, writable: true, enumerable: true, configurable: true }
                                : Object.getOwnPropertyDescriptor(t, k);
                        }
                    });
                    p.b = 5;
                    const f = new Proxy(function(a, b) { return a + b; }, {
                        apply(t, thisArg, args) { return t(...args) * 2; },
                        construct(t, args) { return { sum: t(...args) }; },
                    });
                    const rev = Proxy.revocable({ x: 3 }, {});
                    let revoked = 0;
                    rev.revoke();
                    try { rev.proxy.x; } catch (e) { revoked = 1; }
                    (p.magic === 42 ? 1 : 0)
                        + (p.b === 10 ? 2 : 0)
                        + ('magic' in p ? 4 : 0)
                        + (f(2, 3) === 10 ? 8 : 0)
                        + (new f(3, 4).sum === 7 ? 16 : 0)
                        + (rev.proxy === undefined ? 0 : 0)
                        + (revoked === 1 ? 32 : 0)
                        + (Object.keys(p).join(',') === 'a,b' ? 64 : 0)
                        + (delete p.a && !('a' in target) ? 128 : 0)
                    "#,
                )
                .unwrap();
            assert_eq!(value, 255);

            let reflected: bool = ctx
                .eval(
                    r#"
                    const t = { a: 1 };
                    const p = new Proxy(t, {
                        get(target, key, receiver) {
                            return key === 'magic' ? 7 : target[key];
                        },
                        set(target, key, value) {
                            target[key] = value;
                            return true;
                        }
                    });
                    Reflect.get(p, 'magic') === 7 &&
                    Reflect.set(p, 'b', 2) &&
                    t.b === 2 &&
                    Reflect.has(p, 'a') &&
                    Reflect.ownKeys(p).join(',') === 'a,b' &&
                    Reflect.apply((a, b) => a + b, null, [2, 3]) === 5
                    "#,
                )
                .unwrap();
            assert!(reflected);
        });
    }
}
