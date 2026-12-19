//! JavaScript function registration and invocation, mirroring rquickjs.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use crate::api::{Ctx, Function, Object, Value};
use crate::convert::{FromJs, IntoJs};
use crate::runtime::{Context, Error, Result};
use crate::value::JsValue;

pub(crate) fn map_js_error(realm: &crate::runtime::Realm, value: JsValue) -> Error {
    let message = crate::vm::display_error(realm, value.clone());
    Error::from_value(value, message)
}

pub(crate) fn error_to_js(error: Error) -> JsValue {
    let value = error.value().clone();
    if value.is_undefined() {
        JsValue::string(error.to_string())
    } else {
        value
    }
}

/// A Rust function that can be registered as a JavaScript function.
pub trait IntoJsFunc<'js, P> {
    fn param_requirements() -> ParamRequirement;
    fn call(&self, params: Params<'_, 'js>) -> Result<Value<'js>>;
}

/// Requirements for the number of arguments accepted by a Rust callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParamRequirement {
    min: usize,
    max: usize,
    exhaustive: bool,
}

impl ParamRequirement {
    pub const fn single() -> Self {
        Self {
            min: 1,
            max: 1,
            exhaustive: false,
        }
    }

    pub const fn exhaustive() -> Self {
        Self {
            min: 0,
            max: 0,
            exhaustive: true,
        }
    }

    pub const fn optional() -> Self {
        Self {
            min: 0,
            max: 1,
            exhaustive: false,
        }
    }

    pub const fn any() -> Self {
        Self {
            min: 0,
            max: usize::MAX,
            exhaustive: false,
        }
    }

    pub const fn none() -> Self {
        Self {
            min: 0,
            max: 0,
            exhaustive: false,
        }
    }

    pub const fn combine(self, other: Self) -> Self {
        Self {
            min: self.min.saturating_add(other.min),
            max: self.max.saturating_add(other.max),
            exhaustive: self.exhaustive || other.exhaustive,
        }
    }

    pub fn min(&self) -> usize {
        self.min
    }

    pub fn max(&self) -> usize {
        self.max
    }

    pub fn is_exhaustive(&self) -> bool {
        self.exhaustive
    }
}

/// Values passed to a native Rust callback.
pub struct Params<'a, 'js> {
    ctx: Ctx<'js>,
    function: JsValue,
    this: JsValue,
    args: &'a [JsValue],
    is_constructor: bool,
}

impl<'a, 'js> Params<'a, 'js> {
    pub fn check_params(&self, requirement: ParamRequirement) -> Result<()> {
        if self.args.len() < requirement.min {
            return Err(Error::message(format!(
                "missing arguments: expected at least {}, got {}",
                requirement.min,
                self.args.len()
            )));
        }
        if requirement.exhaustive && self.args.len() > requirement.max {
            return Err(Error::message(format!(
                "too many arguments: expected at most {}, got {}",
                requirement.max,
                self.args.len()
            )));
        }
        Ok(())
    }

    pub fn ctx(&self) -> &Ctx<'js> {
        &self.ctx
    }

    pub fn function(&self) -> Value<'js> {
        Value {
            raw: self.function.clone(),
            ctx: self.ctx,
        }
    }

    pub fn this(&self) -> Value<'js> {
        Value {
            raw: self.this.clone(),
            ctx: self.ctx,
        }
    }

    pub fn arg(&self, index: usize) -> Option<Value<'js>> {
        self.args.get(index).map(|raw| Value {
            raw: raw.clone(),
            ctx: self.ctx,
        })
    }

    pub fn len(&self) -> usize {
        self.args.len()
    }

    pub fn is_empty(&self) -> bool {
        self.args.is_empty()
    }

    pub fn is_constructor(&self) -> bool {
        self.is_constructor
    }

    pub fn access(self) -> ParamsAccessor<'a, 'js> {
        ParamsAccessor {
            params: self,
            offset: 0,
        }
    }
}

/// Sequential access to callback arguments.
pub struct ParamsAccessor<'a, 'js> {
    params: Params<'a, 'js>,
    offset: usize,
}

impl<'a, 'js> ParamsAccessor<'a, 'js> {
    pub fn ctx(&self) -> &Ctx<'js> {
        self.params.ctx()
    }

    pub fn this(&self) -> Value<'js> {
        self.params.this()
    }

    pub fn function(&self) -> Value<'js> {
        self.params.function()
    }

    pub fn arg(&mut self) -> Value<'js> {
        assert!(
            self.offset < self.params.args.len(),
            "arg called too many times"
        );
        let raw = self.params.args[self.offset].clone();
        self.offset += 1;
        Value {
            raw,
            ctx: self.params.ctx,
        }
    }

    pub fn len(&self) -> usize {
        self.params.args.len() - self.offset
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Extract one parameter from a callback argument list.
pub trait FromParam<'js>: Sized {
    fn param_requirement() -> ParamRequirement;
    fn from_param<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self>;
}

impl<'js, T: FromJs<'js>> FromParam<'js> for T {
    fn param_requirement() -> ParamRequirement {
        ParamRequirement::single()
    }

    fn from_param<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self> {
        let ctx = *params.ctx();
        T::from_js(&ctx, params.arg())
    }
}

impl<'js> FromParam<'js> for Ctx<'js> {
    fn param_requirement() -> ParamRequirement {
        ParamRequirement::none()
    }

    fn from_param<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self> {
        Ok(*params.ctx())
    }
}

impl<'js, T: FromJs<'js>> FromParam<'js> for Opt<T> {
    fn param_requirement() -> ParamRequirement {
        ParamRequirement::optional()
    }

    fn from_param<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self> {
        if params.is_empty() {
            Ok(Opt(None))
        } else {
            let ctx = *params.ctx();
            T::from_js(&ctx, params.arg()).map(|value| Opt(Some(value)))
        }
    }
}

impl<'js, T: FromJs<'js>> FromParam<'js> for This<T> {
    fn param_requirement() -> ParamRequirement {
        ParamRequirement::any()
    }

    fn from_param<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self> {
        let ctx = *params.ctx();
        T::from_js(&ctx, params.this()).map(This)
    }
}

impl<'js, T: FromJs<'js>> FromParam<'js> for FuncArg<T> {
    fn param_requirement() -> ParamRequirement {
        ParamRequirement::any()
    }

    fn from_param<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self> {
        let ctx = *params.ctx();
        T::from_js(&ctx, params.function()).map(FuncArg)
    }
}

impl<'js, T: FromJs<'js>> FromParam<'js> for Rest<T> {
    fn param_requirement() -> ParamRequirement {
        ParamRequirement::any()
    }

    fn from_param<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self> {
        let ctx = *params.ctx();
        let mut values = Vec::with_capacity(params.len());
        while !params.is_empty() {
            values.push(T::from_js(&ctx, params.arg())?);
        }
        Ok(Rest(values))
    }
}

impl<'js, T: FromParams<'js>> FromParam<'js> for Flat<T> {
    fn param_requirement() -> ParamRequirement {
        T::param_requirements()
    }

    fn from_param<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self> {
        T::from_params(params).map(Flat)
    }
}

impl<'js> FromParam<'js> for Exhaustive {
    fn param_requirement() -> ParamRequirement {
        ParamRequirement::exhaustive()
    }

    fn from_param<'a>(_params: &mut ParamsAccessor<'a, 'js>) -> Result<Self> {
        Ok(Exhaustive)
    }
}

impl<'js, T: FromJs<'js>> FromParam<'js> for Null<T> {
    fn param_requirement() -> ParamRequirement {
        ParamRequirement::optional()
    }

    fn from_param<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self> {
        if params.is_empty() {
            return Ok(Null(None));
        }
        let ctx = *params.ctx();
        let value = params.arg();
        if value.is_nullish() {
            Ok(Null(None))
        } else {
            T::from_js(&ctx, value).map(|value| Null(Some(value)))
        }
    }
}

/// Extract a tuple of callback parameters.
pub trait FromParams<'js>: Sized {
    fn param_requirements() -> ParamRequirement;
    fn from_params<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self>;
}

macro_rules! impl_from_params {
    ($($name:ident),*) => {
        #[allow(non_snake_case)]
        impl<'js $(,$name)*> FromParams<'js> for ($($name,)*)
        where
            $($name: FromParam<'js>,)*
        {
            fn param_requirements() -> ParamRequirement {
                ParamRequirement::none()$(.combine($name::param_requirement()))*
            }

            #[allow(unused_variables)]
            fn from_params<'a>(params: &mut ParamsAccessor<'a, 'js>) -> Result<Self> {
                Ok(($($name::from_param(params)?,)*))
            }
        }
    };
}

impl_from_params!();
impl_from_params!(A);
impl_from_params!(A, B);
impl_from_params!(A, B, C);
impl_from_params!(A, B, C, D);
impl_from_params!(A, B, C, D, E);
impl_from_params!(A, B, C, D, E, F);
impl_from_params!(A, B, C, D, E, F, G);
impl_from_params!(A, B, C, D, E, F, G, H);

macro_rules! impl_into_js_func {
    ($($name:ident),*) => {
        impl<'js, R, Fun $(,$name)*> IntoJsFunc<'js, ($($name,)*)> for Fun
        where
            Fun: Fn($($name),*) -> R + 'static,
            ($($name,)*): FromParams<'js> + 'static,
            R: IntoJs<'js> + 'static,
        {
            fn param_requirements() -> ParamRequirement {
                <($($name,)*)>::param_requirements()
            }

            #[allow(non_snake_case)]
            fn call(&self, params: Params<'_, 'js>) -> Result<Value<'js>> {
                let ctx = *params.ctx();
                let mut accessor = params.access();
                let ($($name,)*) = <($($name,)*)>::from_params(&mut accessor)?;
                let result = (self)($($name),*);
                result.into_js(&ctx)
            }
        }

        impl<'js, R, Fun, Fut $(,$name)*> IntoJsFunc<'js, ($($name,)*)> for Async<Fun>
        where
            Fun: Fn($($name),*) -> Fut + 'js,
            ($($name,)*): FromParams<'js> + 'js,
            Fut: Future<Output = R> + 'js,
            R: IntoJs<'js> + 'js,
        {
            fn param_requirements() -> ParamRequirement {
                <($($name,)*)>::param_requirements()
            }

            #[allow(non_snake_case)]
            fn call(&self, params: Params<'_, 'js>) -> Result<Value<'js>> {
                let ctx = *params.ctx();
                let mut accessor = params.access();
                let ($($name,)*) = <($($name,)*)>::from_params(&mut accessor)?;
                let future = (self.0)($($name),*);
                crate::promise::Promised(future).into_js(&ctx)
            }
        }

        impl<'js, R, Fun, Fut $(,$name)*> IntoJsFunc<'js, ($($name,)*)> for Async<MutFn<Fun>>
        where
            Fun: FnMut($($name),*) -> Fut + 'js,
            ($($name,)*): FromParams<'js> + 'js,
            Fut: Future<Output = R> + 'js,
            R: IntoJs<'js> + 'js,
        {
            fn param_requirements() -> ParamRequirement {
                <($($name,)*)>::param_requirements()
            }

            #[allow(non_snake_case)]
            fn call(&self, params: Params<'_, 'js>) -> Result<Value<'js>> {
                let ctx = *params.ctx();
                let mut accessor = params.access();
                let ($($name,)*) = <($($name,)*)>::from_params(&mut accessor)?;
                let mut function = self
                    .0
                    .0
                    .try_borrow_mut()
                    .map_err(|_| Error::message("function is already borrowed"))?;
                let future = (function)($($name),*);
                drop(function);
                crate::promise::Promised(future).into_js(&ctx)
            }
        }

        impl<'js, R, Fun, Fut $(,$name)*> IntoJsFunc<'js, ($($name,)*)> for Async<OnceFn<Fun>>
        where
            Fun: FnOnce($($name),*) -> Fut + 'js,
            ($($name,)*): FromParams<'js> + 'js,
            Fut: Future<Output = R> + 'js,
            R: IntoJs<'js> + 'js,
        {
            fn param_requirements() -> ParamRequirement {
                <($($name,)*)>::param_requirements()
            }

            #[allow(non_snake_case)]
            fn call(&self, params: Params<'_, 'js>) -> Result<Value<'js>> {
                let ctx = *params.ctx();
                let mut accessor = params.access();
                let ($($name,)*) = <($($name,)*)>::from_params(&mut accessor)?;
                let function = self
                    .0
                    .0
                    .take()
                    .ok_or_else(|| Error::message("function has already been called"))?;
                let future = (function)($($name),*);
                crate::promise::Promised(future).into_js(&ctx)
            }
        }

        impl<'js, R, Fun $(,$name)*> IntoJsFunc<'js, ($($name,)*)> for MutFn<Fun>
        where
            Fun: FnMut($($name),*) -> R + 'static,
            ($($name,)*): FromParams<'js> + 'static,
            R: IntoJs<'js> + 'static,
        {
            fn param_requirements() -> ParamRequirement {
                <($($name,)*)>::param_requirements()
            }

            #[allow(non_snake_case)]
            fn call(&self, params: Params<'_, 'js>) -> Result<Value<'js>> {
                let ctx = *params.ctx();
                let mut accessor = params.access();
                let ($($name,)*) = <($($name,)*)>::from_params(&mut accessor)?;
                let mut function = self
                    .0
                    .try_borrow_mut()
                    .map_err(|_| Error::message("function is already borrowed"))?;
                let result = (function)($($name),*);
                drop(function);
                result.into_js(&ctx)
            }
        }

        impl<'js, R, Fun $(,$name)*> IntoJsFunc<'js, ($($name,)*)> for OnceFn<Fun>
        where
            Fun: FnOnce($($name),*) -> R + 'static,
            ($($name,)*): FromParams<'js> + 'static,
            R: IntoJs<'js> + 'static,
        {
            fn param_requirements() -> ParamRequirement {
                <($($name,)*)>::param_requirements()
            }

            #[allow(non_snake_case)]
            fn call(&self, params: Params<'_, 'js>) -> Result<Value<'js>> {
                let ctx = *params.ctx();
                let mut accessor = params.access();
                let ($($name,)*) = <($($name,)*)>::from_params(&mut accessor)?;
                let function = self
                    .0
                    .take()
                    .ok_or_else(|| Error::message("function has already been called"))?;
                let result = (function)($($name),*);
                result.into_js(&ctx)
            }
        }
    };
}

impl_into_js_func!();
impl_into_js_func!(A);
impl_into_js_func!(A, B);
impl_into_js_func!(A, B, C);
impl_into_js_func!(A, B, C, D);
impl_into_js_func!(A, B, C, D, E);
impl_into_js_func!(A, B, C, D, E, F);
impl_into_js_func!(A, B, C, D, E, F, G);
impl_into_js_func!(A, B, C, D, E, F, G, H);

/// Wrapper registering a Rust closure that returns a future as a JavaScript
/// async function. The returned JavaScript function produces a Promise.
pub struct Async<T>(pub T);

impl<T> Async<T> {
    pub fn new(function: T) -> Self {
        Self(function)
    }

    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for Async<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

/// Wrapper that implements [`IntoJs`] for a Rust callback.
pub struct Func<T, P>(T, PhantomData<P>);

impl<T, P> Func<T, P> {
    pub fn new(function: T) -> Self {
        Self(function, PhantomData)
    }
}

impl<T, P> From<T> for Func<T, P> {
    fn from(value: T) -> Self {
        Self(value, PhantomData)
    }
}

impl<'js, T, P> IntoJs<'js> for Func<T, P>
where
    T: for<'a> IntoJsFunc<'a, P> + 'static,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Function::new(*ctx, self.0)?.into_js(ctx)
    }
}

/// Wrapper for retrieving/setting the `this` value.
pub struct This<T>(pub T);

/// Wrapper for retrieving the function object being called.
pub struct FuncArg<T>(pub T);

/// Optional callback parameter.
pub struct Opt<T>(pub Option<T>);

/// Rest/spread callback parameters.
pub struct Rest<T>(pub Vec<T>);

/// Optional parameter converted to/from `null`.
pub struct Null<T>(pub Option<T>);

/// Flatten a tuple of parameters into another tuple.
pub struct Flat<T>(pub T);

/// Require that no extra arguments are passed.
pub struct Exhaustive;

macro_rules! wrapper_impls {
    ($($type:ident),* $(,)?) => {
        $(
            impl<T> From<T> for $type<T> {
                fn from(value: T) -> Self {
                    Self(value)
                }
            }

            impl<T> AsRef<T> for $type<T> {
                fn as_ref(&self) -> &T {
                    &self.0
                }
            }

            impl<T> AsMut<T> for $type<T> {
                fn as_mut(&mut self) -> &mut T {
                    &mut self.0
                }
            }

            impl<T> Deref for $type<T> {
                type Target = T;

                fn deref(&self) -> &Self::Target {
                    &self.0
                }
            }

            impl<T> DerefMut for $type<T> {
                fn deref_mut(&mut self) -> &mut Self::Target {
                    &mut self.0
                }
            }
        )*
    };
}

wrapper_impls!(This, FuncArg, Flat);

impl<T> Rest<T> {
    pub fn into_inner(self) -> Vec<T> {
        self.0
    }
}

impl<T> From<Vec<T>> for Rest<T> {
    fn from(value: Vec<T>) -> Self {
        Self(value)
    }
}

impl<T> AsRef<Vec<T>> for Rest<T> {
    fn as_ref(&self) -> &Vec<T> {
        &self.0
    }
}

impl<T> AsMut<Vec<T>> for Rest<T> {
    fn as_mut(&mut self) -> &mut Vec<T> {
        &mut self.0
    }
}

impl<T> Deref for Rest<T> {
    type Target = Vec<T>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for Rest<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T> Opt<T> {
    pub fn into_inner(self) -> Option<T> {
        self.0
    }
}

impl<T> From<Option<T>> for Opt<T> {
    fn from(value: Option<T>) -> Self {
        Self(value)
    }
}

impl<T> AsRef<Option<T>> for Opt<T> {
    fn as_ref(&self) -> &Option<T> {
        &self.0
    }
}

impl<T> AsMut<Option<T>> for Opt<T> {
    fn as_mut(&mut self) -> &mut Option<T> {
        &mut self.0
    }
}

impl<T> Deref for Opt<T> {
    type Target = Option<T>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for Opt<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T> Null<T> {
    pub fn into_inner(self) -> Option<T> {
        self.0
    }
}

impl<T> From<Option<T>> for Null<T> {
    fn from(value: Option<T>) -> Self {
        Self(value)
    }
}

impl<T> AsRef<Option<T>> for Null<T> {
    fn as_ref(&self) -> &Option<T> {
        &self.0
    }
}

impl<T> AsMut<Option<T>> for Null<T> {
    fn as_mut(&mut self) -> &mut Option<T> {
        &mut self.0
    }
}

impl<T> Deref for Null<T> {
    type Target = Option<T>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for Null<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// Wrapper for non-`FnMut` callbacks using interior mutability.
pub struct MutFn<T>(pub RefCell<T>);

impl<T> MutFn<T> {
    pub fn new(value: T) -> Self {
        Self(RefCell::new(value))
    }
}

impl<T> From<T> for MutFn<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> AsRef<RefCell<T>> for MutFn<T> {
    fn as_ref(&self) -> &RefCell<T> {
        &self.0
    }
}

impl<T> Deref for MutFn<T> {
    type Target = RefCell<T>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Wrapper for one-shot callbacks using interior mutability.
pub struct OnceFn<T>(pub Cell<Option<T>>);

impl<T> OnceFn<T> {
    pub fn new(value: T) -> Self {
        Self(Cell::new(Some(value)))
    }
}

impl<T> From<T> for OnceFn<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> AsRef<Cell<Option<T>>> for OnceFn<T> {
    fn as_ref(&self) -> &Cell<Option<T>> {
        &self.0
    }
}

impl<T> Deref for OnceFn<T> {
    type Target = Cell<Option<T>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Build an argument list for calling a JavaScript function.
pub struct Args<'js> {
    ctx: Ctx<'js>,
    this: JsValue,
    arguments: Vec<JsValue>,
}

impl<'js> Args<'js> {
    pub fn new(ctx: Ctx<'js>, capacity: usize) -> Self {
        Self {
            ctx,
            this: JsValue::Undefined,
            arguments: Vec::with_capacity(capacity),
        }
    }

    pub fn ctx(&self) -> &Ctx<'js> {
        &self.ctx
    }

    pub fn push_arg<T: IntoJs<'js>>(&mut self, arg: T) -> Result<()> {
        let value = arg.into_js(&self.ctx)?;
        self.arguments.push(value.into_raw());
        Ok(())
    }

    pub fn push_args<T, I>(&mut self, iter: I) -> Result<()>
    where
        T: IntoJs<'js>,
        I: IntoIterator<Item = T>,
    {
        for arg in iter {
            self.push_arg(arg)?;
        }
        Ok(())
    }

    pub fn this<T: IntoJs<'js>>(&mut self, this: T) -> Result<()> {
        let value = this.into_js(&self.ctx)?;
        self.this = value.into_raw();
        Ok(())
    }

    pub fn take_this(&mut self) -> Value<'js> {
        let raw = std::mem::replace(&mut self.this, JsValue::Undefined);
        Value { raw, ctx: self.ctx }
    }

    pub fn apply<R: FromJs<'js>>(self, function: &Function<'js>) -> Result<R> {
        function.call_raw(self.this, self.arguments)
    }

    pub fn construct<R: FromJs<'js>>(self, function: &Function<'js>) -> Result<R> {
        function.construct_raw(self.arguments)
    }
}

/// Convert a value into one or more function call arguments.
pub trait IntoArg<'js> {
    fn num_args(&self) -> usize;
    fn into_arg(self, args: &mut Args<'js>) -> Result<()>;
}

/// Convert a tuple of Rust values into a JavaScript argument list.
pub trait IntoArgs<'js> {
    fn num_args(&self) -> usize;
    fn into_args(self, args: &mut Args<'js>) -> Result<()>;

    fn apply<R: FromJs<'js>>(self, function: &Function<'js>) -> Result<R>
    where
        Self: Sized,
    {
        let mut args = Args::new(function.ctx(), self.num_args());
        self.into_args(&mut args)?;
        args.apply(function)
    }

    fn construct<R: FromJs<'js>>(self, function: &Function<'js>) -> Result<R>
    where
        Self: Sized,
    {
        let mut args = Args::new(function.ctx(), self.num_args());
        self.into_args(&mut args)?;
        args.construct(function)
    }
}

impl<'js, T: IntoJs<'js>> IntoArg<'js> for T {
    fn num_args(&self) -> usize {
        1
    }

    fn into_arg(self, args: &mut Args<'js>) -> Result<()> {
        args.push_arg(self)
    }
}

impl<'js, T: IntoJs<'js>> IntoArg<'js> for This<T> {
    fn num_args(&self) -> usize {
        0
    }

    fn into_arg(self, args: &mut Args<'js>) -> Result<()> {
        args.this(self.0)
    }
}

impl<'js, T: IntoJs<'js>> IntoArg<'js> for Opt<T> {
    fn num_args(&self) -> usize {
        self.0.is_some() as usize
    }

    fn into_arg(self, args: &mut Args<'js>) -> Result<()> {
        if let Some(value) = self.0 {
            args.push_arg(value)?;
        }
        Ok(())
    }
}

impl<'js, T: IntoJs<'js>> IntoArg<'js> for Rest<T> {
    fn num_args(&self) -> usize {
        self.0.len()
    }

    fn into_arg(self, args: &mut Args<'js>) -> Result<()> {
        args.push_args(self.0)
    }
}

impl<'js, T: IntoJs<'js>> IntoArg<'js> for Null<T> {
    fn num_args(&self) -> usize {
        1
    }

    fn into_arg(self, args: &mut Args<'js>) -> Result<()> {
        match self.0 {
            Some(value) => args.push_arg(value),
            None => args.push_arg(JsValue::Null),
        }
    }
}

impl<'js, T: IntoArgs<'js>> IntoArg<'js> for Flat<T> {
    fn num_args(&self) -> usize {
        self.0.num_args()
    }

    fn into_arg(self, args: &mut Args<'js>) -> Result<()> {
        self.0.into_args(args)
    }
}

macro_rules! impl_into_args {
    ($($name:ident),*) => {
        #[allow(non_snake_case)]
        impl<'js $(,$name)*> IntoArgs<'js> for ($($name,)*)
        where
            $($name: IntoArg<'js>,)*
        {
            fn num_args(&self) -> usize {
                let ($(ref $name,)*) = *self;
                0 $(+ $name.num_args())*
            }

            #[allow(unused_variables)]
            fn into_args(self, args: &mut Args<'js>) -> Result<()> {
                let ($($name,)*) = self;
                $($name.into_arg(args)?;)*
                Ok(())
            }
        }
    };
}

impl_into_args!();
impl_into_args!(A);
impl_into_args!(A, B);
impl_into_args!(A, B, C);
impl_into_args!(A, B, C, D);
impl_into_args!(A, B, C, D, E);
impl_into_args!(A, B, C, D, E, F);
impl_into_args!(A, B, C, D, E, F, G);
impl_into_args!(A, B, C, D, E, F, G, H);

impl<'js> Function<'js> {
    pub fn ctx(&self) -> Ctx<'js> {
        self.object.ctx
    }

    /// Register a Rust closure as a JavaScript function.
    pub fn new<P, F>(ctx: Ctx<'js>, function: F) -> Result<Self>
    where
        F: for<'a> IntoJsFunc<'a, P> + 'static,
    {
        let weak_realm = std::rc::Rc::downgrade(&ctx.context.realm);
        let length = F::param_requirements().min() as u32;
        let raw = ctx.with_realm(move |realm| {
            let value = realm.native_function("", length, move |realm, this, arguments| {
                let Some(realm_handle) = weak_realm.upgrade() else {
                    return Err(JsValue::string("runtime context has been dropped"));
                };
                let context = Context {
                    realm: realm_handle,
                };
                let call_ctx = Ctx::with_realm_ptr(&context, realm);
                let params = Params {
                    ctx: call_ctx,
                    function: JsValue::Undefined,
                    this: this.clone(),
                    args: arguments,
                    is_constructor: false,
                };
                params
                    .check_params(F::param_requirements())
                    .map_err(error_to_js)?;
                match function.call(params) {
                    Ok(value) => Ok(value.into_raw()),
                    Err(error) => Err(error_to_js(error)),
                }
            });
            match value {
                JsValue::Object(object) => crate::object::Object::from_ref(object),
                _ => unreachable!("native function is always an object"),
            }
        });
        Ok(Self {
            object: Object::from_raw(ctx, raw),
        })
    }

    fn call_raw<R: FromJs<'js>>(&self, this: JsValue, arguments: Vec<JsValue>) -> Result<R> {
        let ctx = self.object.ctx;
        let result = ctx.with_realm(|realm| -> Result<JsValue> {
            let result = crate::vm::call_value(
                realm,
                JsValue::Object(self.object.raw.to_ref()),
                this,
                &arguments,
            )
            .map_err(|value| map_js_error(realm, value))?;
            realm
                .drain_jobs()
                .map_err(|value| map_js_error(realm, value))?;
            Ok(result)
        })?;
        R::from_js(&ctx, Value { raw: result, ctx })
    }

    fn construct_raw<R: FromJs<'js>>(&self, arguments: Vec<JsValue>) -> Result<R> {
        let ctx = self.object.ctx;
        let result = ctx.with_realm(|realm| -> Result<JsValue> {
            let result = crate::vm::construct_value(
                realm,
                JsValue::Object(self.object.raw.to_ref()),
                &arguments,
            )
            .map_err(|value| map_js_error(realm, value))?;
            realm
                .drain_jobs()
                .map_err(|value| map_js_error(realm, value))?;
            Ok(result)
        })?;
        R::from_js(&ctx, Value { raw: result, ctx })
    }

    pub fn call<A: IntoArgs<'js>, R: FromJs<'js>>(&self, arguments: A) -> Result<R> {
        arguments.apply(self)
    }

    pub fn call_with_this<A: IntoArgs<'js>, R: FromJs<'js>>(
        &self,
        this: &Value<'js>,
        arguments: A,
    ) -> Result<R> {
        let mut args = Args::new(self.ctx(), arguments.num_args());
        args.this(this.clone())?;
        arguments.into_args(&mut args)?;
        args.apply(self)
    }

    pub fn construct<A: IntoArgs<'js>, R: FromJs<'js>>(&self, arguments: A) -> Result<R> {
        arguments.construct(self)
    }

    pub fn set_name(&self, name: impl AsRef<str>) -> Result<()> {
        let ctx = self.ctx();
        let name = name.as_ref().into_js(&ctx)?.into_raw();
        self.object.raw.define(
            "name",
            crate::object::Property::new(name, None, None, false, false, true),
        );
        Ok(())
    }

    pub fn with_name(self, name: impl AsRef<str>) -> Result<Self> {
        self.set_name(name)?;
        Ok(self)
    }

    pub fn set_length(&self, length: usize) -> Result<()> {
        let ctx = self.ctx();
        let length = length.into_js(&ctx)?.into_raw();
        self.object.raw.define(
            "length",
            crate::object::Property::new(length, None, None, false, false, true),
        );
        Ok(())
    }

    pub fn with_length(self, length: usize) -> Result<Self> {
        self.set_length(length)?;
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Runtime;

    #[test]
    fn registers_simple_rust_functions() {
        let runtime = Runtime::new().expect("runtime");
        runtime
            .context()
            .with(|ctx| -> Result<()> {
                let add = Function::new(ctx, |a: i32, b: i32| a + b)?;
                ctx.globals().set("add", add)?;
                let result: i32 = ctx.eval("add(2, 3)")?;
                assert_eq!(result, 5);

                let wrap = Function::new(ctx, |text: String| format!("<{text}>"))?;
                ctx.globals().set("wrap", wrap)?;
                let result: String = ctx.eval("wrap('hi')")?;
                assert_eq!(result, "<hi>");

                let zero = Function::new(ctx, || 42)?;
                assert_eq!(zero.call::<_, i32>(())?, 42);

                let sum = Function::new(ctx, |values: Vec<i32>| values.into_iter().sum::<i32>())?;
                ctx.globals().set("sum", sum)?;
                let result: i32 = ctx.eval("sum([1, 2, 3])")?;
                assert_eq!(result, 6);

                fn multiply(a: i32, b: i32) -> i32 {
                    a * b
                }
                let multiply = Function::new(ctx, multiply)?;
                ctx.globals().set("multiply", multiply)?;
                let result: i32 = ctx.eval("multiply(6, 7)")?;
                assert_eq!(result, 42);

                let make_list = Function::new(ctx, || vec![1i32, 2, 3])?;
                ctx.globals().set("makeList", make_list)?;
                let result: Vec<i32> = ctx.eval("makeList()")?;
                assert_eq!(result, vec![1, 2, 3]);

                ctx.globals()
                    .set("negate", Func::from(|value: f64| -value))?;
                let result: f64 = ctx.eval("negate(2.5)")?;
                assert_eq!(result, -2.5);

                let mut count = 0;
                let next = Function::new(
                    ctx,
                    MutFn::from(move || {
                        count += 1;
                        count
                    }),
                )?;
                ctx.globals().set("next", next)?;
                let result: i32 =
                    ctx.eval("[next(), next(), next()].join(',') === '1,2,3' ? 1 : 0")?;
                assert_eq!(result, 1);

                let named = Function::new(ctx, |a: i32| a * 2)?
                    .with_name("double")?
                    .with_length(1)?;
                ctx.globals().set("double", named)?;
                let name: String = ctx.eval("double.name")?;
                let length: i32 = ctx.eval("double.length")?;
                assert_eq!(name, "double");
                assert_eq!(length, 1);
                Ok(())
            })
            .expect("with context");
    }

    #[test]
    fn calls_js_functions_with_rust_values() {
        let runtime = Runtime::new().expect("runtime");
        runtime
            .context()
            .with(|ctx| -> Result<()> {
                let add: Function = ctx.eval("(a, b) => a + b")?;
                let result: i32 = add.call((2, 3))?;
                assert_eq!(result, 5);

                let join: Function = ctx.eval("(...parts) => parts.join('-')")?;
                let result: String = join.call((Rest(vec!["a".to_string(), "b".to_string()]),))?;
                assert_eq!(result, "a-b");

                let greet: Function = ctx.eval("name => `hello ${name}`")?;
                let result: String = greet.call(("world".to_string(),))?;
                assert_eq!(result, "hello world");

                let method: Function = ctx.eval("(function (x) { return this.base + x; })")?;
                let object = ctx.object();
                object.set("method", method)?;
                object.set("base", 10)?;
                ctx.globals().set("obj", object)?;
                let result: i32 = ctx.eval("obj.method(5)")?;
                assert_eq!(result, 15);
                Ok(())
            })
            .expect("with context");
    }

    #[test]
    fn supports_optional_rest_and_this_parameters() {
        let runtime = Runtime::new().expect("runtime");
        runtime
            .context()
            .with(|ctx| -> Result<()> {
                let optional = Function::new(ctx, |value: Opt<i32>| value.0.unwrap_or(7))?;
                assert_eq!(optional.call::<_, i32>(())?, 7);
                assert_eq!(optional.call::<_, i32>((5,))?, 5);

                let rest = Function::new(ctx, |head: i32, tail: Rest<i32>| {
                    head + tail.0.into_iter().sum::<i32>()
                })?;
                assert_eq!(rest.call::<_, i32>((1, 2, 3, 4))?, 10);

                let with_this = Function::new(ctx, |this: This<i32>, value: i32| this.0 + value)?;
                assert_eq!(with_this.call::<_, i32>((This(10), 5))?, 15);

                let once = OnceFn::new(|| 99);
                let once = Function::new(ctx, once)?;
                assert_eq!(once.call::<_, i32>(())?, 99);
                assert!(once.call::<_, i32>(()).is_err());
                Ok(())
            })
            .expect("with context");
    }

    #[test]
    fn assigned_function_prototype_is_not_replaced() {
        let runtime = Runtime::new().expect("runtime");
        runtime
            .context()
            .with(|ctx| -> Result<()> {
                let ok: bool = ctx.eval(
                    r#"
                    Object.prototype.inheritsFrom = function(shuper) {
                        function Inheriter() {}
                        Inheriter.prototype = shuper.prototype;
                        this.prototype = new Inheriter();
                        this.superConstructor = shuper;
                    };
                    function Base(x) { this.x = x; }
                    Base.prototype.hello = function() { return this.x; };
                    function Derived(x) {
                        Derived.superConstructor.call(this, x);
                    }
                    Derived.inheritsFrom(Base);
                    const instance = new Derived(7);
                    instance.hello() === 7;
                    "#,
                )?;
                assert!(ok);
                Ok(())
            })
            .expect("with context");
    }
}
