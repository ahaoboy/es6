//! rquickjs-shaped public handles.
//!
//! Internally the engine uses `JsValue` and `Object` directly. The handles in
//! this module add the lifetime relationship between a context and the values
//! created from it, so callers cannot keep a handle after its context is gone.
//!
//! Type-specific handles live in submodules (`bigint`, `buffer`, `proxy`,
//! `symbol`) and are re-exported from the crate root; this module holds the
//! shared `Ctx` / `Value` / `Object` / `Array` / `Function` primitives.

pub mod bigint;
pub mod buffer;
pub mod proxy;
pub mod symbol;

use std::marker::PhantomData;

use crate::convert::{FromAtom, FromIteratorJs, FromJs, IntoAtom, IntoJs};
use crate::module::{Module, ModuleRegistry};
use crate::object::PropKey;
use crate::runtime::{Context, Error, Realm, Result};
use crate::value::JsValue;

/// A borrowed context, equivalent to `rquickjs::Ctx<'js>`.
#[derive(Clone, Copy)]
pub struct Ctx<'js> {
    pub(crate) context: &'js Context,
    /// Direct realm access used while a native function callback is running;
    /// the VM already holds the exclusive realm borrow in that case.
    pub(crate) realm: Option<*mut Realm>,
    _marker: PhantomData<&'js ()>,
}

impl<'js> Ctx<'js> {
    pub(crate) fn new(context: &'js Context) -> Self {
        Self {
            context,
            realm: None,
            _marker: PhantomData,
        }
    }

    pub(crate) fn with_realm_ptr(context: &'js Context, realm: &mut Realm) -> Self {
        Self {
            context,
            realm: Some(realm as *mut Realm),
            _marker: PhantomData,
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn with_realm<R>(&self, f: impl FnOnce(&mut Realm) -> R) -> R {
        match self.realm {
            // SAFETY: only created for the duration of a native callback where
            // the VM already owns the exclusive realm borrow.
            Some(realm) => {
                let realm = unsafe { &mut *realm };
                let _guard = crate::runtime::ActiveRealmGuard::enter(realm);
                f(realm)
            }
            None => {
                let active = crate::runtime::active_realm();
                if !active.is_null() && active == self.context.realm.as_ptr() {
                    // SAFETY: the VM/executor currently owns this realm while
                    // running a callback or polling a local future.
                    let realm = unsafe { &mut *active };
                    let _guard = crate::runtime::ActiveRealmGuard::enter(realm);
                    return f(realm);
                }
                let mut realm = self.context.realm.borrow_mut();
                let _guard = crate::runtime::ActiveRealmGuard::enter(&mut realm);
                f(&mut realm)
            }
        }
    }

    fn eval_raw(&self, source: &str) -> Result<JsValue> {
        let active = crate::runtime::active_realm();
        if self.realm.is_none()
            && (active.is_null() || active != self.context.realm.as_ptr())
        {
            return self.context.eval(source);
        }
        let program = crate::parser::parse(source).map_err(|error| {
            Error::syntax(error.message, error.offset, error.line, error.column)
        })?;
        let definition = crate::compiler::compile_program(&program).map_err(|error| {
            if error.offset > 0 || error.line > 0 {
                Error::syntax(error.message, error.offset, error.line, error.column)
            } else {
                Error::message(error.to_string())
            }
        })?;
        self.with_realm(|realm| {
            let global = realm.global.clone();
            let value = crate::vm::execute_script(realm, definition, JsValue::Object(global))
                .map_err(|value| {
                    let message = crate::vm::display_error(realm, value.clone());
                    let mut error = Error::from_value(value, message);
                    if let Some(offset) = crate::vm::take_error_offset() {
                        let (line, column) = crate::runtime::line_column(source, offset);
                        error = error.with_position(offset, line, column);
                    }
                    error
                })?;
            realm.drain_jobs().map_err(|value| {
                let message = crate::vm::display_error(realm, value.clone());
                Error::from_value(value, message)
            })?;
            Ok(value)
        })
    }

    pub fn eval<T: FromJs<'js>, S: AsRef<str>>(&self, source: S) -> Result<T> {
        let raw = self.eval_raw(source.as_ref())?;
        T::from_js(self, Value { raw, ctx: *self })
    }

    pub fn eval_file<T: FromJs<'js>, P: AsRef<std::path::Path>>(&self, path: P) -> Result<T> {
        let path = path.as_ref();
        let source =
            std::fs::read_to_string(path).map_err(|error| Error::message(error.to_string()))?;
        let raw = self.eval_raw(&source)?;
        T::from_js(self, Value { raw, ctx: *self })
    }

    pub fn globals(&self) -> Object<'js> {
        let raw = self.with_realm(|realm| crate::object::Object::from_ref(realm.global.clone()));
        Object::from_raw(*self, raw)
    }

    /// `JS_NewModuleDef` (quickjs.c:4415): parse and compile a module.
    pub fn declare_module(&self, name: &str, source: &str) -> Result<Module<'js>> {
        Module::declare(*self, name, source)
    }

    /// Compile and register a JavaScript module for later imports.
    pub fn define_module(&self, name: &str, source: &str) -> Result<()> {
        self.context.define_module(name, source)
    }

    /// Read a JavaScript module from `path` and register it under `name`.
    pub fn define_module_file(&self, name: &str, path: impl AsRef<std::path::Path>) -> Result<()> {
        self.context.define_module_file(name, path)
    }

    /// Module registry handle for assembling JavaScript and host modules.
    pub fn modules(&self) -> ModuleRegistry {
        self.context.modules()
    }

    /// Declare and evaluate a module, returning its exports namespace.
    pub fn eval_module(&self, name: &str, source: &str) -> Result<Object<'js>> {
        self.declare_module(name, source)?.eval()
    }

    /// Declare and evaluate a module, extracting its `default` export.
    pub fn eval_module_default<T: FromJs<'js>>(&self, name: &str, source: &str) -> Result<T> {
        self.declare_module(name, source)?.eval_default()
    }

    /// Parse a JSON document into a JavaScript value.
    pub fn parse_json(&self, text: &str) -> Result<Value<'js>> {
        Ok(Value {
            raw: self.context.parse_json(text)?,
            ctx: *self,
        })
    }

    /// Serialize a value through the realm's `JSON.stringify`, like
    /// `rquickjs::Ctx`'s JSON helpers.
    pub fn stringify_json(&self, value: &Value<'js>) -> Result<String> {
        match self.context.to_json(&value.raw)? {
            JsValue::String(text) => Ok(text.to_string()),
            _ => Ok("undefined".to_string()),
        }
    }

    pub fn object(&self) -> Object<'js> {
        let raw = self.with_realm(|realm| crate::object::Object::from_ref(realm.object()));
        Object::from_raw(*self, raw)
    }

    pub fn array(&self) -> Array<'js> {
        let raw = self.with_realm(|realm| crate::object::Object::from_ref(realm.array(Vec::new())));
        Array {
            object: Object::from_raw(*self, raw),
        }
    }

    pub fn value<T: IntoJs<'js>>(&self, value: T) -> Result<Value<'js>> {
        value.into_js(self)
    }

    pub fn eval_value<S: AsRef<str>>(&self, source: S) -> Result<Value<'js>> {
        let raw = self.eval_raw(source.as_ref())?;
        Ok(Value { raw, ctx: *self })
    }

    pub fn undefined(&self) -> Value<'js> {
        Value {
            raw: JsValue::Undefined,
            ctx: *self,
        }
    }

    pub fn null(&self) -> Value<'js> {
        Value {
            raw: JsValue::Null,
            ctx: *self,
        }
    }

    pub fn to_string(&self, value: &Value<'js>) -> Result<String> {
        self.with_realm(|realm| {
            crate::vm::to_string(realm, value.raw.clone()).map_err(|value| {
                let message = crate::vm::display_error(realm, value.clone());
                Error::from_value(value, message)
            })
        })
    }

    pub fn to_number(&self, value: &Value<'js>) -> Result<f64> {
        self.with_realm(|realm| {
            crate::vm::to_numeric(realm, value.raw.clone()).map_err(|value| {
                let message = crate::vm::display_error(realm, value.clone());
                Error::from_value(value, message)
            })
        })
    }

    pub(crate) fn execute_pending_job_realm(&self) -> Result<bool> {
        self.with_realm(|realm| match realm.execute_pending_job() {
            None => Ok(false),
            Some(Ok(())) => Ok(true),
            Some(Err(value)) => {
                let message = crate::vm::display_error(realm, value.clone());
                Err(Error::from_value(value, message))
            }
        })
    }

    /// Run one pending promise/await job or poll a runnable Rust future.
    pub fn execute_pending_job(&self) -> Result<bool> {
        self.execute_pending_job_realm()
    }

    pub fn is_job_pending(&self) -> bool {
        self.with_realm(|realm| realm.has_pending_job())
    }

    pub fn run_jobs(&self) -> Result<()> {
        self.with_realm(|realm| {
            realm.drain_jobs().map_err(|value| {
                let message = crate::vm::display_error(realm, value.clone());
                Error::from_value(value, message)
            })
        })
    }

    pub fn drain_jobs(&self) -> Result<()> {
        self.run_jobs()
    }

    /// Create a promise together with its resolve and reject functions.
    pub fn promise(&self) -> Result<(crate::promise::Promise<'js>, Function<'js>, Function<'js>)> {
        let (promise, resolve, reject) =
            self.with_realm(crate::promise::new_promise_capability);
        let promise = crate::promise::Promise::from_object(Object {
            raw: crate::object::Object::from_ref(promise),
            ctx: *self,
        });
        let resolve = Function {
            object: Object {
                raw: crate::object::Object::from_ref(resolve),
                ctx: *self,
            },
        };
        let reject = Function {
            object: Object {
                raw: crate::object::Object::from_ref(reject),
                ctx: *self,
            },
        };
        Ok((promise, resolve, reject))
    }

    /// Spawn a Rust future on the local executor. The future is polled while
    /// JavaScript jobs run or the host drives the context with `run_jobs`.
    #[allow(unsafe_code)]
    pub fn spawn<F>(&self, future: F)
    where
        F: std::future::Future<Output = ()> + 'js,
    {
        let task: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'js>> =
            Box::pin(future);
        // SAFETY: the task lives in the realm and is driven while the context
        // is alive; JS handles captured by the future are GC-rooted.
        let erased: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'static>> =
            unsafe { std::mem::transmute(task) };
        self.with_realm(|realm| realm.spawn_task(erased));
    }
}

/// A JavaScript value tied to the context that created it.
#[derive(Clone)]
pub struct Value<'js> {
    pub(crate) raw: JsValue,
    pub(crate) ctx: Ctx<'js>,
}

impl<'js> Value<'js> {
    pub fn is_undefined(&self) -> bool {
        self.raw.is_undefined()
    }

    pub fn is_null(&self) -> bool {
        self.raw.is_null()
    }

    pub fn is_nullish(&self) -> bool {
        self.raw.is_nullish()
    }

    pub fn is_bool(&self) -> bool {
        self.raw.is_bool()
    }

    pub fn is_number(&self) -> bool {
        self.raw.is_number()
    }

    pub fn is_string(&self) -> bool {
        self.raw.is_string()
    }

    pub fn is_object(&self) -> bool {
        self.raw.is_object()
    }

    pub fn is_function(&self) -> bool {
        self.raw.is_function()
    }

    pub fn is_promise(&self) -> bool {
        crate::promise::promise_object(&self.raw).is_some()
    }

    pub fn as_promise(&self) -> Option<crate::promise::Promise<'js>> {
        crate::promise::promise_object(&self.raw)?;
        let object = self.as_object()?;
        Some(crate::promise::Promise::from_object(object))
    }

    pub fn into_promise(self) -> Option<crate::promise::Promise<'js>> {
        let promise = self.as_promise()?;
        Some(promise)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.raw {
            JsValue::Bool(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        self.raw.as_number()
    }

    pub fn as_string(&self) -> Option<String> {
        self.raw.as_string().map(|value| value.to_string())
    }

    pub fn into_string(self) -> Option<String> {
        self.raw.as_string().map(|value| value.to_string())
    }

    pub fn as_object(&self) -> Option<Object<'js>> {
        self.raw
            .as_object()
            .map(|raw| Object { raw, ctx: self.ctx })
    }

    pub fn as_function(&self) -> Option<Function<'js>> {
        if !self.raw.is_function() {
            return None;
        }
        self.raw.as_object().map(|raw| Function {
            object: Object { raw, ctx: self.ctx },
        })
    }

    pub fn into_raw(self) -> JsValue {
        self.raw
    }

    /// Convert this value into a Rust type through [`FromJs`].
    pub fn get<T: FromJs<'js>>(&self) -> Result<T> {
        T::from_js(&self.ctx, self.clone())
    }

    /// Deserialize this value with serde into a Rust type.
    #[cfg(feature = "serde")]
    pub fn as_serde<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        crate::convert::from_js_value(self.raw.clone())
    }

    pub fn ctx(&self) -> Ctx<'js> {
        self.ctx
    }
}

impl<'js> std::fmt::Debug for Value<'js> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.raw.fmt(formatter)
    }
}

/// Object handle with the context attached, so property access can run
/// accessors and coercion like `rquickjs::Object<'js>`.
#[derive(Clone)]
pub struct Object<'js> {
    pub(crate) raw: crate::object::Object,
    pub(crate) ctx: Ctx<'js>,
}

impl<'js> Object<'js> {
    pub(crate) fn from_raw(ctx: Ctx<'js>, raw: crate::object::Object) -> Self {
        Self { raw, ctx }
    }

    /// Create a new ordinary object.
    pub fn new(ctx: Ctx<'js>) -> Result<Self> {
        Ok(ctx.object())
    }

    pub fn as_value(&self) -> Value<'js> {
        self.clone().into_value()
    }

    pub fn from_value(value: &Value<'js>) -> Option<Self> {
        value.as_object()
    }

    /// Read a property as a context-bound value, preserving the lifetime
    /// relationship of the rquickjs API.
    pub fn get_value(&self, key: impl IntoAtom<'js>) -> Result<Value<'js>> {
        self.get::<_, Value<'js>>(key)
    }

    pub fn get<K: IntoAtom<'js>, V: FromJs<'js>>(&self, key: K) -> Result<V> {
        let key = key.into_atom(&self.ctx)?;
        let value = self.ctx.with_realm(|realm| {
            crate::vm::get_value_property(realm, &JsValue::Object(self.raw.to_ref()), &key).map_err(
                |value| {
                    let message = crate::vm::display_error(realm, value.clone());
                    Error::from_value(value, message)
                },
            )
        })?;
        V::from_js(
            &self.ctx,
            Value {
                raw: value,
                ctx: self.ctx,
            },
        )
    }

    /// Read a property and deserialize it with serde into a Rust type.
    #[cfg(feature = "serde")]
    pub fn get_serde<T: serde::de::DeserializeOwned>(&self, key: impl IntoAtom<'js>) -> Result<T> {
        let value: JsValue = self.get::<_, JsValue>(key)?;
        crate::convert::from_js_value(value)
    }

    pub fn set<K: IntoAtom<'js>, V: IntoJs<'js>>(&self, key: K, value: V) -> Result<()> {
        let key = key.into_atom(&self.ctx)?;
        let value = value.into_js(&self.ctx)?;
        self.ctx.with_realm(|realm| {
            crate::vm::set_value_property(
                realm,
                &JsValue::Object(self.raw.to_ref()),
                &key,
                value.into_raw(),
                true,
            )
            .map_err(|value| {
                let message = crate::vm::display_error(realm, value.clone());
                Error::from_value(value, message)
            })
        })
    }

    fn enumerable_atoms(&self) -> Vec<PropKey> {
        let value = JsValue::Object(self.raw.to_ref());
        self.ctx
            .with_realm(|realm| {
                crate::vm::proxy::enumerable_own_keys_value(realm, &value)
                    .unwrap_or_default()
            })
            .into_iter()
            .filter(|key| !matches!(key, PropKey::Symbol(_)))
            .collect()
    }

    pub fn len(&self) -> usize {
        self.enumerable_atoms().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn keys<K: FromAtom<'js>>(&self) -> ObjectKeysIter<'js, K> {
        ObjectKeysIter {
            keys: self.enumerable_atoms().into_iter(),
            ctx: self.ctx,
            marker: PhantomData,
        }
    }

    pub fn props<K: FromAtom<'js>, V: FromJs<'js>>(&self) -> ObjectIter<'js, K, V> {
        ObjectIter {
            keys: self.enumerable_atoms().into_iter(),
            object: self.clone(),
            marker: PhantomData,
        }
    }

    pub fn values<V: FromJs<'js>>(&self) -> ObjectValuesIter<'js, V> {
        ObjectValuesIter {
            keys: self.enumerable_atoms().into_iter(),
            object: self.clone(),
            marker: PhantomData,
        }
    }

    pub fn is_array(&self) -> bool {
        self.raw.is_array()
    }

    pub fn is_function(&self) -> bool {
        self.raw.to_ref().borrow().is_function()
    }

    pub fn into_value(self) -> Value<'js> {
        Value {
            raw: JsValue::Object(self.raw.into_ref()),
            ctx: self.ctx,
        }
    }

    pub fn into_raw(self) -> crate::object::Object {
        self.raw
    }
}

impl std::fmt::Debug for Object<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Object")
    }
}

impl PartialEq for Object<'_> {
    fn eq(&self, other: &Self) -> bool {
        crate::gc::Gc::ptr_eq(&self.raw.to_ref(), &other.raw.to_ref())
    }
}

impl Eq for Object<'_> {}

impl std::hash::Hash for Object<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let pointer = self.raw.to_ref().as_ref()
            as *const crate::gc::GcRefCell<crate::object::ObjectData>
            as usize;
        pointer.hash(state);
    }
}

impl<'js, K, V> FromIteratorJs<'js, (K, V)> for Object<'js>
where
    K: IntoAtom<'js>,
    V: IntoJs<'js>,
{
    type Item = (PropKey, Value<'js>);

    fn from_iter_js<T>(ctx: &Ctx<'js>, iter: T) -> Result<Self>
    where
        T: IntoIterator<Item = (K, V)>,
    {
        let object = ctx.object();
        for (key, value) in iter {
            object.set(key, value)?;
        }
        Ok(object)
    }
}

/// Iterator over own enumerable keys of an object.
pub struct ObjectKeysIter<'js, K> {
    keys: std::vec::IntoIter<PropKey>,
    ctx: Ctx<'js>,
    marker: PhantomData<K>,
}

impl<'js, K: FromAtom<'js>> Iterator for ObjectKeysIter<'js, K> {
    type Item = Result<K>;

    fn next(&mut self) -> Option<Self::Item> {
        let key = self.keys.next()?;
        Some(K::from_atom(&self.ctx, key))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.keys.size_hint()
    }
}

impl<'js, K: FromAtom<'js>> ExactSizeIterator for ObjectKeysIter<'js, K> {}

impl<'js, K: FromAtom<'js>> std::iter::FusedIterator for ObjectKeysIter<'js, K> {}

/// Iterator over own enumerable `(key, value)` pairs of an object.
pub struct ObjectIter<'js, K, V> {
    keys: std::vec::IntoIter<PropKey>,
    object: Object<'js>,
    marker: PhantomData<(K, V)>,
}

impl<'js, K: FromAtom<'js>, V: FromJs<'js>> Iterator for ObjectIter<'js, K, V> {
    type Item = Result<(K, V)>;

    fn next(&mut self) -> Option<Self::Item> {
        let key = self.keys.next()?;
        let converted = match K::from_atom(&self.object.ctx, key.clone()) {
            Ok(key) => key,
            Err(error) => return Some(Err(error)),
        };
        let value = match self.object.get::<_, Value<'js>>(key) {
            Ok(value) => value,
            Err(error) => return Some(Err(error)),
        };
        Some(V::from_js(&self.object.ctx, value).map(|value| (converted, value)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.keys.size_hint()
    }
}

impl<'js, K: FromAtom<'js>, V: FromJs<'js>> ExactSizeIterator for ObjectIter<'js, K, V> {}

impl<'js, K: FromAtom<'js>, V: FromJs<'js>> std::iter::FusedIterator for ObjectIter<'js, K, V> {}

/// Iterator over own enumerable values of an object.
pub struct ObjectValuesIter<'js, V> {
    keys: std::vec::IntoIter<PropKey>,
    object: Object<'js>,
    marker: PhantomData<V>,
}

impl<'js, V: FromJs<'js>> Iterator for ObjectValuesIter<'js, V> {
    type Item = Result<V>;

    fn next(&mut self) -> Option<Self::Item> {
        let key = self.keys.next()?;
        let value = match self.object.get::<_, Value<'js>>(key) {
            Ok(value) => value,
            Err(error) => return Some(Err(error)),
        };
        Some(V::from_js(&self.object.ctx, value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.keys.size_hint()
    }
}

impl<'js, V: FromJs<'js>> ExactSizeIterator for ObjectValuesIter<'js, V> {}

impl<'js, V: FromJs<'js>> std::iter::FusedIterator for ObjectValuesIter<'js, V> {}

/// Array handle.
#[derive(Clone)]
pub struct Array<'js> {
    object: Object<'js>,
}

impl<'js> Array<'js> {
    pub fn from_value(value: &Value<'js>) -> Option<Self> {
        let object = value.as_object()?;
        object.raw.is_array().then_some(Self { object })
    }

    pub fn new(ctx: Ctx<'js>, items: impl IntoIterator<Item = JsValue>) -> Self {
        Self {
            object: Object {
                raw: ctx.context.array(items),
                ctx,
            },
        }
    }

    pub fn len(&self) -> usize {
        self.object.raw.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get<V: FromJs<'js>>(&self, index: usize) -> Result<V> {
        self.object.get(index)
    }

    pub fn set<V: IntoJs<'js>>(&self, index: usize, value: V) -> Result<()> {
        self.object.set(index, value)
    }

    pub fn push<V: IntoJs<'js>>(&self, value: V) -> Result<()> {
        let value = value.into_js(&self.object.ctx)?;
        self.object.raw.push(value.into_raw());
        Ok(())
    }

    pub fn iter<T: FromJs<'js>>(&self) -> ArrayIter<'js, T> {
        ArrayIter {
            array: self.clone(),
            index: 0,
            count: self.len(),
            marker: PhantomData,
        }
    }

    pub fn into_object(self) -> Object<'js> {
        self.object
    }

    pub fn into_value(self) -> Value<'js> {
        self.object.into_value()
    }
}

impl<'js, A: IntoJs<'js>> FromIteratorJs<'js, A> for Array<'js> {
    type Item = Value<'js>;

    fn from_iter_js<T>(ctx: &Ctx<'js>, iter: T) -> Result<Self>
    where
        T: IntoIterator<Item = A>,
    {
        let array = ctx.array();
        for item in iter {
            array.push(item)?;
        }
        Ok(array)
    }
}

/// Iterator over JavaScript array elements.
pub struct ArrayIter<'js, T> {
    array: Array<'js>,
    index: usize,
    count: usize,
    marker: PhantomData<T>,
}

impl<'js, T: FromJs<'js>> Iterator for ArrayIter<'js, T> {
    type Item = Result<T>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.index < self.count {
            let value = self.array.get(self.index);
            self.index += 1;
            Some(value)
        } else {
            None
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.count - self.index;
        (len, Some(len))
    }
}

impl<'js, T: FromJs<'js>> DoubleEndedIterator for ArrayIter<'js, T> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.index < self.count {
            self.count -= 1;
            Some(self.array.get(self.count))
        } else {
            None
        }
    }
}

impl<'js, T: FromJs<'js>> ExactSizeIterator for ArrayIter<'js, T> {}

impl<'js, T: FromJs<'js>> std::iter::FusedIterator for ArrayIter<'js, T> {}

impl<'js> IntoIterator for Array<'js> {
    type Item = Result<Value<'js>>;
    type IntoIter = ArrayIter<'js, Value<'js>>;

    fn into_iter(self) -> Self::IntoIter {
        ArrayIter {
            count: self.len(),
            array: self,
            index: 0,
            marker: PhantomData,
        }
    }
}

/// Function handle.
#[derive(Clone)]
pub struct Function<'js> {
    pub(crate) object: Object<'js>,
}

impl<'js> Function<'js> {
    pub fn from_value(value: &Value<'js>) -> Option<Self> {
        value.as_function()
    }

    pub fn into_object(self) -> Object<'js> {
        self.object
    }

    pub fn into_value(self) -> Value<'js> {
        self.object.into_value()
    }
}
