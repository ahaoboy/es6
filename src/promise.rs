//! Promise reactions and the microtask queue.
//!
//! Promise state, reactions and the job list mirror `JSPromiseData` /
//! `JSContext.job_list` in QuickJS; jobs are drained by
//! `JS_ExecutePendingJob` (quickjs.c:2525). Native handlers carry their
//! captured state in GC-visible data cells, the equivalent of QuickJS C
//! functions with data (`js_c_function_data`, quickjs.c:6595) whose payloads
//! `mark_children` walks (quickjs.c:7255).
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context as TaskContext, Poll, Waker};

use crate::api::{Ctx, Object as ApiObject, Value};
use crate::convert::{FromJs, IntoJs};
use crate::gc::{Gc, GcRefCell};
use crate::object::{
    AwaitReaction, NativeData, ObjRef, ObjectKind, PromiseReaction, PromiseState as RawPromiseState,
    PropKey,
};
use crate::runtime::{Context, Error, Realm, Result};
use crate::value::{JsResult, JsValue};
use crate::vm::Job;

pub fn is_promise_object(object: &ObjRef) -> bool {
    matches!(object.borrow().kind, ObjectKind::Promise(_))
}

pub fn promise_object(value: &JsValue) -> Option<ObjRef> {
    let object = value.as_object()?;
    is_promise_object(&object.to_ref()).then(|| object.to_ref())
}

pub fn state(object: &ObjRef) -> Option<(RawPromiseState, JsValue)> {
    match &object.borrow().kind {
        ObjectKind::Promise(promise) => Some((promise.state, promise.value.clone())),
        _ => None,
    }
}

pub fn fulfill(realm: &mut Realm, promise: &ObjRef, value: JsValue) -> JsResult<()> {
    settle(realm, promise, RawPromiseState::Fulfilled, value)
}

pub fn reject(realm: &mut Realm, promise: &ObjRef, value: JsValue) -> JsResult<()> {
    settle(realm, promise, RawPromiseState::Rejected, value)
}

fn settle(
    realm: &mut Realm,
    promise: &ObjRef,
    state: RawPromiseState,
    value: JsValue,
) -> JsResult<()> {
    let reactions = {
        let mut object = promise.borrow_mut();
        let ObjectKind::Promise(data) = &mut object.kind else {
            return Err(realm.type_error("Invalid promise"));
        };
        if data.state != RawPromiseState::Pending {
            return Ok(());
        }
        data.state = state;
        data.value = value.clone();
        std::mem::take(&mut data.reactions)
    };
    for reaction in reactions {
        realm.enqueue_job(Job::Reaction {
            reaction,
            state,
            value: value.clone(),
        });
    }
    Ok(())
}

/// Create a pending promise together with its resolve/reject functions.
pub(crate) fn new_promise_capability(realm: &mut Realm) -> (ObjRef, ObjRef, ObjRef) {
    let promise = realm.promise();
    let data: NativeData = Gc::new(GcRefCell::new(vec![JsValue::Object(promise.clone())]));
    let resolve = realm.native_function_data("", 1, data.clone(), capability_resolve);
    let reject = realm.native_function_data("", 1, data, capability_reject);
    let resolve = match resolve {
        JsValue::Object(object) => object,
        _ => unreachable!("native resolver is an object"),
    };
    let reject = match reject {
        JsValue::Object(object) => object,
        _ => unreachable!("native rejecter is an object"),
    };
    (promise, resolve, reject)
}

fn capability_resolve(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    if let Some(JsValue::Object(promise)) = data.first()
        && matches!(state(promise), Some((RawPromiseState::Pending, _)))
    {
        resolve(realm, promise, crate::builtins::arg(arguments, 0))?;
    }
    Ok(JsValue::Undefined)
}

fn capability_reject(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    if let Some(JsValue::Object(promise)) = data.first()
        && matches!(state(promise), Some((RawPromiseState::Pending, _)))
    {
        reject(realm, promise, crate::builtins::arg(arguments, 0))?;
    }
    Ok(JsValue::Undefined)
}

/// `PromiseResolve`: unwrap our own promises, adopt foreign thenables.
pub fn resolve_value(realm: &mut Realm, value: JsValue) -> JsResult<ObjRef> {
    if let Some(promise) = promise_object(&value) {
        return Ok(promise);
    }
    let promise = realm.promise();
    resolve(realm, &promise, value)?;
    Ok(promise)
}

/// `js_promise_resolve_function`: a self-resolving promise rejects.
pub fn resolve(realm: &mut Realm, promise: &ObjRef, value: JsValue) -> JsResult<()> {
    if let JsValue::Object(object) = &value
        && Gc::ptr_eq(object, promise)
    {
        return reject(
            realm,
            promise,
            realm.type_error("Chaining cycle detected for promise"),
        );
    }
    if let Some(target) = promise_object(&value) {
        return attach(realm, &target, None, None, Some(promise.clone()));
    }
    if let JsValue::Object(object) = &value {
        let then = match crate::vm::get_value_property(
            realm,
            &JsValue::Object(object.clone()),
            &PropKey::from("then"),
        ) {
            Ok(then) => then,
            Err(error) => return reject(realm, promise, error),
        };
        if then.is_function() {
            // PromiseResolveThenableJob (ES2022 27.2.1.3.2): the `then` call
            // runs as a queued job, never synchronously.
            realm.enqueue_job(Job::Thenable {
                promise: promise.clone(),
                thenable: value.clone(),
                then,
            });
            return Ok(());
        }
    }
    fulfill(realm, promise, value)
}

pub fn then(
    realm: &mut Realm,
    this: &JsValue,
    on_fulfilled: JsValue,
    on_rejected: JsValue,
) -> JsResult<JsValue> {
    let object = promise_object(this).ok_or_else(|| realm.type_error("Invalid promise"))?;
    let result = realm.promise();
    attach(
        realm,
        &object,
        on_fulfilled.is_function().then_some(on_fulfilled),
        on_rejected.is_function().then_some(on_rejected),
        Some(result.clone()),
    )?;
    Ok(JsValue::Object(result))
}

/// Record a reaction. Settled promises enqueue it immediately so callbacks
/// always run from the job queue, like QuickJS' promise jobs.
pub fn attach(
    realm: &mut Realm,
    promise: &ObjRef,
    on_fulfilled: Option<JsValue>,
    on_rejected: Option<JsValue>,
    result: Option<ObjRef>,
) -> JsResult<()> {
    attach_reaction(
        realm,
        promise,
        PromiseReaction {
            on_fulfilled,
            on_rejected,
            promise: result,
            await_resume: None,
        },
    )
}

fn attach_reaction(
    realm: &mut Realm,
    promise: &ObjRef,
    reaction: PromiseReaction,
) -> JsResult<()> {
    let settled = {
        let mut object = promise.borrow_mut();
        let ObjectKind::Promise(data) = &mut object.kind else {
            return Err(realm.type_error("Invalid promise"));
        };
        match data.state {
            RawPromiseState::Pending => {
                data.reactions.push(reaction);
                return Ok(());
            }
            state => Some((state, data.value.clone())),
        }
    };
    let Some((state, value)) = settled else {
        return Ok(());
    };
    realm.enqueue_job(Job::Reaction {
        reaction,
        state,
        value,
    });
    Ok(())
}

/// Attach an await continuation directly to the awaited promise. The
/// suspended frame lives in the reaction record itself, so no async-frame
/// object or native resolve/reject functions are allocated per `await`.
pub(crate) fn await_value(
    realm: &mut Realm,
    value: JsValue,
    frame: Box<crate::vm::Frame>,
    completion: ObjRef,
) -> JsResult<()> {
    if matches!(value, JsValue::Object(_)) {
        let promise = resolve_value(realm, value)?;
        return attach_reaction(
            realm,
            &promise,
            PromiseReaction {
                on_fulfilled: None,
                on_rejected: None,
                promise: None,
                await_resume: Some(AwaitReaction { frame, completion }),
            },
        );
    }
    // Awaiting a primitive yields once to the microtask queue without
    // creating an intermediate promise.
    realm.enqueue_job(Job::Resume {
        frame,
        completion,
        result: Ok(value),
    });
    Ok(())
}

pub fn reaction(realm: &mut Realm, reaction: PromiseReaction, state: RawPromiseState, value: JsValue) {
    if let Some(await_resume) = reaction.await_resume {
        let result = match state {
            RawPromiseState::Fulfilled => Ok(value),
            RawPromiseState::Rejected => Err(value),
            RawPromiseState::Pending => return,
        };
        let _ = crate::vm::resume_frame(
            realm,
            await_resume.frame,
            await_resume.completion,
            result,
        );
        return;
    }
    let handler = match state {
        RawPromiseState::Fulfilled => reaction.on_fulfilled,
        RawPromiseState::Rejected => reaction.on_rejected,
        RawPromiseState::Pending => None,
    };
    let Some(result) = reaction.promise else {
        if let Some(handler) = handler {
            let _ = crate::vm::call_value(realm, handler, JsValue::Undefined, &[value]);
        }
        return;
    };
    let Some(handler) = handler else {
        if matches!(state, RawPromiseState::Fulfilled) {
            let _ = fulfill(realm, &result, value);
        } else {
            let _ = reject(realm, &result, value);
        }
        return;
    };
    match crate::vm::call_value(realm, handler, JsValue::Undefined, &[value]) {
        Ok(value) => {
            let _ = resolve(realm, &result, value);
        }
        Err(error) => {
            crate::vm::clear_error_offset();
            let _ = reject(realm, &result, error);
        }
    }
}

/// `Promise.prototype.finally` (ES2022 27.7.4.5): the callback's returned
/// thenable is awaited before the chain settles, exactly like the spec's
/// `then` composition.
pub fn finally(realm: &mut Realm, this: &JsValue, callback: JsValue) -> JsResult<JsValue> {
    if !callback.is_function() {
        return then(realm, this, callback.clone(), callback);
    }
    let promise = promise_object(this).ok_or_else(|| realm.type_error("Invalid promise"))?;
    let result = realm.promise();
    let data: NativeData = Gc::new(GcRefCell::new(vec![
        JsValue::Object(result.clone()),
        callback,
    ]));
    let on_fulfilled = realm.native_function_data("", 1, data.clone(), finally_then);
    let on_rejected = realm.native_function_data("", 1, data, finally_catch);
    // The pass-through result is settled by the chained data functions, not
    // by these handlers' return values, exactly like the spec's `then`
    // composition of `finally`.
    attach(realm, &promise, Some(on_fulfilled), Some(on_rejected), None)?;
    Ok(JsValue::Object(result))
}

/// Called with the settled value: run the callback, await its result, then
/// fulfill with the original value.
fn finally_then(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    let result = data[0].clone();
    let callback = data[1].clone();
    let value = crate::builtins::arg(arguments, 0);
    let callback_result = run_finally_callback(realm, &callback)?;
    let chained = resolve_value(realm, callback_result)?;
    let data: NativeData = Gc::new(GcRefCell::new(vec![result, value]));
    let settle = realm.native_function_data("", 1, data.clone(), pass_fulfilled);
    let propagate = realm.native_function_data("", 1, data, propagate_rejection);
    attach(realm, &chained, Some(settle), Some(propagate), None)?;
    Ok(JsValue::Undefined)
}
/// Called with the settled rejection: run the callback, await its result,
/// then reject with the original error (or the callback's own rejection).
fn finally_catch(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    let result = data[0].clone();
    let callback = data[1].clone();
    let error = crate::builtins::arg(arguments, 0);
    let callback_result = run_finally_callback(realm, &callback)?;
    let chained = resolve_value(realm, callback_result)?;
    let data: NativeData = Gc::new(GcRefCell::new(vec![result, error]));
    let settle = realm.native_function_data("", 1, data.clone(), reject_with_captured);
    let propagate = realm.native_function_data("", 1, data, propagate_rejection);
    attach(realm, &chained, Some(settle), Some(propagate), None)?;
    Ok(JsValue::Undefined)
}

/// The callback's synchronous exception propagates immediately.
fn run_finally_callback(realm: &mut Realm, callback: &JsValue) -> JsResult<JsValue> {
    crate::vm::call_value(realm, callback.clone(), JsValue::Undefined, &[])
}

/// Fulfill the target promise with the captured original value.
fn pass_fulfilled(
    realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    if let (Some(result), Some(value)) = (
        data.first().and_then(|value| value.as_object()),
        data.get(1),
    ) {
        fulfill(realm, &result.into_ref(), value.clone())?;
    }
    Ok(JsValue::Undefined)
}

/// Reject the target promise with the captured original error.
fn reject_with_captured(
    realm: &mut Realm,
    _this: &JsValue,
    _arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    if let (Some(result), Some(error)) = (
        data.first().and_then(|value| value.as_object()),
        data.get(1),
    ) {
        reject(realm, &result.into_ref(), error.clone())?;
    }
    Ok(JsValue::Undefined)
}

/// Reject the target promise with the propagated rejection.
fn propagate_rejection(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    if let Some(result) = data.first().and_then(|value| value.as_object()) {
        reject(
            realm,
            &result.into_ref(),
            crate::builtins::arg(arguments, 0),
        )?;
    }
    Ok(JsValue::Undefined)
}

/// `Promise.all` (ES2022 27.2.4.1). Shared mutable state lives in a
/// combinator record object held by the element function data cells, the
/// same shape QuickJS uses for its promise combinators.
pub fn all(realm: &mut Realm, iterable: JsValue) -> JsResult<JsValue> {
    let items = match crate::vm::iterable_items(realm, iterable) {
        Ok(items) => items,
        Err(error) => return rejected(realm, error),
    };
    let result = realm.promise();
    if items.is_empty() {
        let empty = realm.array(Vec::new());
        fulfill(realm, &result, JsValue::Object(empty))?;
        return Ok(JsValue::Object(result));
    }
    let record = combinator_record(realm, &result, items.len());
    for (index, item) in items.into_iter().enumerate() {
        let promise = resolve_value(realm, item)?;
        let element: NativeData = Gc::new(GcRefCell::new(vec![
            JsValue::Object(record.clone()),
            JsValue::number(index as f64),
        ]));
        let on_fulfilled = realm.native_function_data("", 1, element.clone(), all_resolve_element);
        let on_rejected = realm.native_function_data("", 1, element, all_reject_element);
        attach(realm, &promise, Some(on_fulfilled), Some(on_rejected), None)?;
    }
    Ok(JsValue::Object(result))
}

/// `Promise.race` (ES2022 27.2.4.4): the first settlement wins.
pub fn race(realm: &mut Realm, iterable: JsValue) -> JsResult<JsValue> {
    let items = match crate::vm::iterable_items(realm, iterable) {
        Ok(items) => items,
        Err(error) => return rejected(realm, error),
    };
    let result = realm.promise();
    let record = combinator_record(realm, &result, 0);
    for item in items {
        let promise = resolve_value(realm, item)?;
        let element: NativeData = Gc::new(GcRefCell::new(vec![JsValue::Object(record.clone())]));
        let on_fulfilled = realm.native_function_data("", 1, element.clone(), race_resolve_element);
        let on_rejected = realm.native_function_data("", 1, element, race_reject_element);
        attach(realm, &promise, Some(on_fulfilled), Some(on_rejected), None)?;
    }
    Ok(JsValue::Object(result))
}

/// Internal combinator record: `result`, `remaining`, `done` and `values`,
/// mirroring QuickJS' promise combinator records. Plain own properties of
/// an ordinary object, so the GC walks them through the data cells.
fn combinator_record(realm: &Realm, result: &ObjRef, count: usize) -> ObjRef {
    let record = realm.object();
    let mut data = record.borrow_mut();
    data.define(
        "result",
        crate::object::Property::data(JsValue::Object(result.clone())),
    );
    data.define(
        "remaining",
        crate::object::Property::data(JsValue::number(count as f64)),
    );
    data.define("done", crate::object::Property::data(JsValue::Bool(false)));
    let values = realm.array(Vec::new());
    data.define(
        "values",
        crate::object::Property::data(JsValue::Object(values)),
    );
    drop(data);
    record
}

fn record_field(record: &ObjRef, name: &str) -> Option<JsValue> {
    record.borrow().get_own_value(&PropKey::from(name))
}

fn record_number(record: &ObjRef, name: &str) -> f64 {
    record_field(record, name)
        .and_then(|value| value.as_number())
        .unwrap_or(f64::NAN)
}

fn record_bool(record: &ObjRef, name: &str) -> bool {
    record_field(record, name)
        .as_ref()
        .map(crate::vm::to_boolean)
        .unwrap_or(false)
}

fn set_record_field(record: &ObjRef, name: &str, value: JsValue) {
    record
        .borrow_mut()
        .define(name, crate::object::Property::data(value));
}

/// The `Promise.all` element resolve function: store the element value and
/// fulfill with the values array once every element has arrived
/// (ES2022 27.2.4.1.1).
fn all_resolve_element(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    let record = data[0]
        .as_object()
        .map(|object| object.into_ref())
        .ok_or_else(|| realm.type_error("Invalid combinator record"))?;
    let index = match data.get(1).and_then(JsValue::as_number) {
        Some(number) if number.fract() == 0.0 && number >= 0.0 => number as usize,
        _ => return Ok(JsValue::Undefined),
    };
    if record_bool(&record, "done") {
        return Ok(JsValue::Undefined);
    }
    let values = record_field(&record, "values")
        .and_then(|value| value.as_object())
        .ok_or_else(|| realm.type_error("Invalid combinator record"))?;
    values.set_index(index, crate::builtins::arg(arguments, 0));
    let remaining = record_number(&record, "remaining") - 1.0;
    set_record_field(&record, "remaining", JsValue::number(remaining));
    if remaining <= 0.0 {
        set_record_field(&record, "done", JsValue::Bool(true));
        let result = record_field(&record, "result")
            .and_then(|value| value.as_object())
            .map(|object| object.into_ref())
            .ok_or_else(|| realm.type_error("Invalid combinator record"))?;
        let values = record_field(&record, "values").unwrap_or(JsValue::Undefined);
        fulfill(realm, &result, values)?;
    }
    Ok(JsValue::Undefined)
}

/// The `Promise.all` element reject function: first rejection rejects the
/// result promise.
fn all_reject_element(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    let record = data[0]
        .as_object()
        .map(|object| object.into_ref())
        .ok_or_else(|| realm.type_error("Invalid combinator record"))?;
    if !record_bool(&record, "done") {
        set_record_field(&record, "done", JsValue::Bool(true));
        let result = record_field(&record, "result")
            .and_then(|value| value.as_object())
            .map(|object| object.into_ref())
            .ok_or_else(|| realm.type_error("Invalid combinator record"))?;
        reject(realm, &result, crate::builtins::arg(arguments, 0))?;
    }
    Ok(JsValue::Undefined)
}

fn race_resolve_element(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    let record = data[0]
        .as_object()
        .map(|object| object.into_ref())
        .ok_or_else(|| realm.type_error("Invalid combinator record"))?;
    if !record_bool(&record, "done") {
        set_record_field(&record, "done", JsValue::Bool(true));
        let result = record_field(&record, "result")
            .and_then(|value| value.as_object())
            .map(|object| object.into_ref())
            .ok_or_else(|| realm.type_error("Invalid combinator record"))?;
        fulfill(realm, &result, crate::builtins::arg(arguments, 0))?;
    }
    Ok(JsValue::Undefined)
}

fn race_reject_element(
    realm: &mut Realm,
    _this: &JsValue,
    arguments: &[JsValue],
    data: &[JsValue],
) -> JsResult<JsValue> {
    let record = data[0]
        .as_object()
        .map(|object| object.into_ref())
        .ok_or_else(|| realm.type_error("Invalid combinator record"))?;
    if !record_bool(&record, "done") {
        set_record_field(&record, "done", JsValue::Bool(true));
        let result = record_field(&record, "result")
            .and_then(|value| value.as_object())
            .map(|object| object.into_ref())
            .ok_or_else(|| realm.type_error("Invalid combinator record"))?;
        reject(realm, &result, crate::builtins::arg(arguments, 0))?;
    }
    Ok(JsValue::Undefined)
}

fn rejected(realm: &mut Realm, error: JsValue) -> JsResult<JsValue> {
    crate::vm::clear_error_offset();
    let promise = realm.promise();
    reject(realm, &promise, error)?;
    Ok(JsValue::Object(promise))
}

/// Public promise state, matching the rquickjs naming.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PromiseState {
    Pending,
    Resolved,
    Rejected,
}

fn map_state(state: RawPromiseState) -> PromiseState {
    match state {
        RawPromiseState::Pending => PromiseState::Pending,
        RawPromiseState::Fulfilled => PromiseState::Resolved,
        RawPromiseState::Rejected => PromiseState::Rejected,
    }
}

fn mark_handled(promise: &ObjRef) {
    if let ObjectKind::Promise(data) = &mut promise.borrow_mut().kind {
        data.handled = true;
    }
}

fn error_to_js(error: Error) -> JsValue {
    let value = error.value().clone();
    if value.is_undefined() {
        JsValue::string(error.to_string())
    } else {
        value
    }
}

/// A JavaScript promise tied to a context.
#[derive(Clone)]
pub struct Promise<'js> {
    pub(crate) object: ApiObject<'js>,
}

impl<'js> std::ops::Deref for Promise<'js> {
    type Target = ApiObject<'js>;

    fn deref(&self) -> &Self::Target {
        &self.object
    }
}

impl<'js> Promise<'js> {
    pub(crate) fn from_object(object: ApiObject<'js>) -> Self {
        Self { object }
    }

    pub fn from_value(value: &Value<'js>) -> Option<Self> {
        value.as_promise()
    }

    pub fn as_object(&self) -> &ApiObject<'js> {
        &self.object
    }

    pub fn into_object(self) -> ApiObject<'js> {
        self.object
    }

    pub fn as_value(&self) -> Value<'js> {
        Value {
            raw: JsValue::Object(self.object.raw.to_ref()),
            ctx: self.object.ctx,
        }
    }

    pub fn into_value(self) -> Value<'js> {
        Value {
            raw: JsValue::Object(self.object.raw.into_ref()),
            ctx: self.object.ctx,
        }
    }

    pub fn ctx(&self) -> Ctx<'js> {
        self.object.ctx
    }

    /// Create a pending promise together with its resolve and reject
    /// functions, like `rquickjs::Promise::new`.
    pub fn new(ctx: &Ctx<'js>) -> Result<(Self, crate::api::Function<'js>, crate::api::Function<'js>)> {
        ctx.promise()
    }

    pub fn state(&self) -> PromiseState {
        let raw = self.object.raw.to_ref();
        match state(&raw) {
            Some((state, _)) => map_state(state),
            None => PromiseState::Pending,
        }
    }

    /// Return the settled value if available. Rejected promises mark
    /// themselves handled and surface a JS error carrying the rejection value.
    pub fn result<T: FromJs<'js>>(&self) -> Option<Result<T>> {
        let raw = self.object.raw.to_ref();
        let (state, value) = state(&raw)?;
        match state {
            RawPromiseState::Pending => None,
            RawPromiseState::Fulfilled => Some(T::from_js(
                &self.object.ctx,
                Value {
                    raw: value,
                    ctx: self.object.ctx,
                },
            )),
            RawPromiseState::Rejected => {
                mark_handled(&raw);
                let ctx = self.object.ctx;
                let error = ctx.with_realm(|realm| {
                    let message = crate::vm::display_error(realm, value.clone());
                    Error::from_value(value.clone(), message)
                });
                Some(Err(error))
            }
        }
    }

    /// Drive the JS job queue and the local Rust executor until this promise
    /// settles, returning its converted value.
    pub fn finish<T: FromJs<'js>>(&self) -> Result<T> {
        loop {
            if let Some(result) = self.result::<T>() {
                return result;
            }
            if !self.object.ctx.execute_pending_job_realm()? {
                return Err(Error::message("Promise is still pending"));
            }
        }
    }

    pub fn then(&self) -> Result<crate::api::Function<'js>> {
        self.object.get("then")
    }

    pub fn catch(&self) -> Result<crate::api::Function<'js>> {
        self.object.get("catch")
    }

    pub fn finally(&self) -> Result<crate::api::Function<'js>> {
        self.object.get("finally")
    }

    /// Wrap a Rust future into a JavaScript promise. The future is polled by
    /// the local executor while JavaScript jobs run.
    pub fn wrap_future<F, R>(ctx: &Ctx<'js>, future: F) -> Result<Self>
    where
        F: Future<Output = R> + 'js,
        R: IntoJs<'js> + 'js,
    {
        let weak = Rc::downgrade(&ctx.context.realm);
        let promise_raw = ctx.with_realm(|realm| realm.promise());
        let task_promise = promise_raw.clone();
        let task = async move {
            let output = future.await;
            let Some(realm_handle) = weak.upgrade() else {
                return;
            };
            let local_context = Context {
                realm: realm_handle,
            };
            let local_ctx = Ctx::new(&local_context);
            // SAFETY: `local_context` owns the realm handle for the duration
            // of this poll. The conversion only borrows it synchronously;
            // extending the phantom lifetime allows reusing `R: IntoJs<'js>`.
            let js_ctx: Ctx<'js> = unsafe { std::mem::transmute(local_ctx) };
            let settled = match output.into_js(&js_ctx) {
                Ok(value) => Ok(value.into_raw()),
                Err(error) => Err(error_to_js(error)),
            };
            let _ = local_ctx.with_realm(|realm| match settled {
                Ok(value) => resolve(realm, &task_promise, value),
                Err(error) => reject(realm, &task_promise, error),
            });
        };
        let task: Pin<Box<dyn Future<Output = ()> + 'js>> = Box::pin(task);
        // SAFETY: tasks live inside the realm and are driven while the
        // context is alive. Captured JS handles are ref-counted GC handles and
        // the future is dropped with the realm if it never completes.
        let erased: Pin<Box<dyn Future<Output = ()> + 'static>> =
            unsafe { std::mem::transmute(task) };
        ctx.with_realm(|realm| realm.spawn_task(erased));
        Ok(Self {
            object: ApiObject::from_raw(
                *ctx,
                crate::object::Object::from_ref(promise_raw),
            ),
        })
    }

    pub fn into_future<T: FromJs<'js>>(self) -> PromiseFuture<'js, T> {
        PromiseFuture {
            promise: self,
            waker: None,
            subscribed: false,
            marker: PhantomData,
        }
    }
}

impl<'js> FromJs<'js> for Promise<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        let Some(promise) = value.as_promise() else {
            return Err(Error::message("expected a promise"));
        };
        Ok(promise)
    }
}

impl<'js> IntoJs<'js> for Promise<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.into_value())
    }
}

/// Future adapter for a JavaScript promise.
#[must_use = "futures do nothing unless you `.await` or poll them"]
pub struct PromiseFuture<'js, T> {
    promise: Promise<'js>,
    waker: Option<Rc<RefCell<Option<Waker>>>>,
    subscribed: bool,
    marker: PhantomData<T>,
}

impl<'js, T> Unpin for PromiseFuture<'js, T> {}

impl<'js, T> Future for PromiseFuture<'js, T>
where
    T: FromJs<'js>,
{
    type Output = Result<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if let Some(result) = this.promise.result::<T>() {
            return Poll::Ready(result);
        }
        if !this.subscribed {
            let waker = Rc::new(RefCell::new(Some(cx.waker().clone())));
            let raw = this.promise.object.raw.to_ref();
            let w1 = waker.clone();
            let w2 = waker.clone();
            let attached = this.promise.object.ctx.with_realm(|realm| {
                let wake1 = realm.native_function("", 1, move |_, _, _| {
                    if let Some(waker) = w1.borrow().as_ref() {
                        waker.wake_by_ref();
                    }
                    Ok(JsValue::Undefined)
                });
                let wake2 = realm.native_function("", 1, move |_, _, _| {
                    if let Some(waker) = w2.borrow().as_ref() {
                        waker.wake_by_ref();
                    }
                    Ok(JsValue::Undefined)
                });
                attach(realm, &raw, Some(wake1), Some(wake2), None)
            });
            if let Err(value) = attached {
                let ctx = this.promise.object.ctx;
                let message = ctx.with_realm(|realm| crate::vm::display_error(realm, value.clone()));
                return Poll::Ready(Err(Error::from_value(value, message)));
            }
            this.waker = Some(waker);
            this.subscribed = true;
        } else if let Some(waker) = &this.waker {
            *waker.borrow_mut() = Some(cx.waker().clone());
        }
        if let Some(result) = this.promise.result::<T>() {
            return Poll::Ready(result);
        }
        Poll::Pending
    }
}

/// A value that may or may not be a promise, like `rquickjs::MaybePromise`.
#[derive(Clone)]
pub struct MaybePromise<'js>(Value<'js>);

impl<'js> std::ops::Deref for MaybePromise<'js> {
    type Target = Value<'js>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'js> MaybePromise<'js> {
    pub fn as_value(&self) -> &Value<'js> {
        &self.0
    }

    pub fn into_value(self) -> Value<'js> {
        self.0
    }

    pub fn from_value(value: Value<'js>) -> Self {
        Self(value)
    }

    pub fn ctx(&self) -> Ctx<'js> {
        self.0.ctx
    }

    pub fn state(&self) -> PromiseState {
        match self.0.as_promise() {
            Some(promise) => promise.state(),
            None => PromiseState::Resolved,
        }
    }

    pub fn result<T: FromJs<'js>>(&self) -> Option<Result<T>> {
        match self.0.as_promise() {
            Some(promise) => promise.result(),
            None => Some(T::from_js(&self.0.ctx, self.0.clone())),
        }
    }

    pub fn finish<T: FromJs<'js>>(&self) -> Result<T> {
        match self.0.as_promise() {
            Some(promise) => promise.finish(),
            None => T::from_js(&self.0.ctx, self.0.clone()),
        }
    }

    pub fn into_future<T: FromJs<'js>>(self) -> MaybePromiseFuture<'js, T> {
        if let Some(promise) = self.0.as_promise() {
            MaybePromiseFuture(MaybePromiseFutureInner::Future(promise.into_future()))
        } else {
            MaybePromiseFuture(MaybePromiseFutureInner::Ready(self.0))
        }
    }
}

impl<'js> FromJs<'js> for MaybePromise<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Ok(Self(value))
    }
}

impl<'js> IntoJs<'js> for MaybePromise<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.0)
    }
}

enum MaybePromiseFutureInner<'js, T> {
    Ready(Value<'js>),
    Future(PromiseFuture<'js, T>),
}

/// Future adapter for a value that may be a promise.
#[must_use = "futures do nothing unless you `.await` or poll them"]
pub struct MaybePromiseFuture<'js, T>(MaybePromiseFutureInner<'js, T>);

impl<'js, T> Unpin for MaybePromiseFuture<'js, T> {}

impl<'js, T> Future for MaybePromiseFuture<'js, T>
where
    T: FromJs<'js>,
{
    type Output = Result<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        match &mut self.get_mut().0 {
            MaybePromiseFutureInner::Ready(value) => {
                Poll::Ready(T::from_js(&value.ctx, value.clone()))
            }
            MaybePromiseFutureInner::Future(future) => Pin::new(future).poll(cx),
        }
    }
}

/// Wrapper converting a Rust future into a JavaScript promise.
pub struct Promised<T>(pub T);

impl<T> Promised<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for Promised<T> {
    fn from(future: T) -> Self {
        Self(future)
    }
}

impl<'js, F, R> IntoJs<'js> for Promised<F>
where
    F: Future<Output = R> + 'js,
    R: IntoJs<'js> + 'js,
{
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Promise::wrap_future(ctx, self.0).map(Promise::into_value)
    }
}

#[cfg(test)]
mod tests {
    use crate::runtime::Runtime;
    use crate::{Async, Function, MaybePromise, Promise, PromiseState, Promised};

    #[test]
    fn js_async_await_ordering_and_errors() {
        let runtime = Runtime::new().expect("runtime");
        runtime
            .context()
            .with(|ctx| -> crate::Result<()> {
                let promise: Promise = ctx.eval(
                    r#"
                    (async () => {
                        globalThis.log = [];
                        async function a() {
                            log.push(1);
                            await undefined;
                            log.push(2);
                        }
                        const aP = a();
                        log.push(0);
                        Promise.resolve().then(() => log.push(3));
                        await aP;
                        await Promise.resolve().then(() => log.push(4));
                        await new Promise(resolve => { log.push(5); resolve(); });
                        return log.join(',');
                    })()
                    "#,
                )?;
                let log: String = promise.finish()?;
                assert_eq!(log, "1,0,2,3,4,5");

                let promise: Promise = ctx.eval(
                    r#"
                    (async () => {
                        async function inner(x) {
                            if (x === 2) throw new Error('two');
                            return x * 10;
                        }
                        let caught = '';
                        try {
                            await inner(1);
                            await inner(2);
                        } catch (error) {
                            caught = error.message;
                        }
                        let sum = await 1;
                        sum += await Promise.resolve(2);
                        const handled = await Promise.reject('r').catch(e => 'handled:' + e);
                        return caught + '|' + sum + '|' + handled;
                    })()
                    "#,
                )?;
                let value: String = promise.finish()?;
                assert_eq!(value, "two|3|handled:r");

                let rejected: Promise = ctx.eval("(async () => { throw 'boom'; })()")?;
                assert_eq!(rejected.state(), PromiseState::Rejected);
                assert!(rejected.finish::<()>().is_err());
                Ok(())
            })
            .expect("with context");
    }

    #[test]
    fn promise_capability_and_maybe_promise() {
        let runtime = Runtime::new().expect("runtime");
        runtime
            .context()
            .with(|ctx| -> crate::Result<()> {
                let (promise, resolve, _reject) = Promise::new(&ctx)?;
                assert_eq!(promise.state(), PromiseState::Pending);
                resolve.call::<_, ()>((7,))?;
                assert_eq!(promise.state(), PromiseState::Resolved);
                let value: i32 = promise.finish()?;
                assert_eq!(value, 7);

                let plain: MaybePromise = ctx.eval("40 + 2")?;
                assert_eq!(plain.state(), PromiseState::Resolved);
                assert_eq!(plain.finish::<i32>()?, 42);

                let wrapped: MaybePromise = ctx.eval("Promise.resolve(9)")?;
                assert_eq!(wrapped.finish::<i32>()?, 9);
                Ok(())
            })
            .expect("with context");
    }

    #[test]
    fn async_rust_function_is_awaitable_from_js() {
        let runtime = Runtime::new().expect("runtime");
        runtime
            .context()
            .with(|ctx| -> crate::Result<()> {
                let double = Function::new(
                    ctx,
                    Async(|value: i32| async move { value * 2 }),
                )?;
                ctx.globals().set("rustDouble", double.clone())?;
                let promise: Promise =
                    ctx.eval("(async () => await rustDouble(21))()")?;
                assert_eq!(promise.state(), PromiseState::Resolved);
                assert_eq!(promise.finish::<i32>()?, 42);
                let direct: Promise = double.call((21,))?;
                assert_eq!(direct.finish::<i32>()?, 42);

                let reject = Function::new(
                    ctx,
                    Async(|| async {
                        crate::Result::<i32>::Err(crate::Error::message("boom"))
                    }),
                )?;
                ctx.globals().set("rustReject", reject)?;
                let promise: Promise = ctx.eval(
                    "(async () => { try { await rustReject(); return 'no'; } catch (e) { return 'caught:' + e; } })()",
                )?;
                assert_eq!(promise.finish::<String>()?, "caught:boom");
                Ok(())
            })
            .expect("with context");
    }

    #[test]
    fn rust_futures_and_js_async_functions_interop() {
        let runtime = Runtime::new().expect("runtime");
        runtime
            .context()
            .with(|ctx| -> crate::Result<()> {
                let promised = Promised::from(async { 42 });
                let check: Function = ctx
                    .eval("(async function(v) { const x = await v; return x + 1; })")?;
                let promise: Promise = check.call((promised,))?;
                assert_eq!(promise.finish::<i32>()?, 43);

                let js_async: Function = ctx.eval(
                    "(async (x) => { const y = await Promise.resolve(x); return y * 3; })",
                )?;
                let outer = Promise::wrap_future(&ctx, async move {
                    let awaited: Promise = js_async.call((14,)).unwrap();
                    let value: i32 = awaited.into_future::<i32>().await.unwrap();
                    value + 1
                })?;
                assert_eq!(outer.finish::<i32>()?, 43);

                // Task A awaits a promise resolved by another spawned task.
                let chained = Promise::wrap_future(&ctx, async move {
                    let (promise, resolve, _reject) = ctx.promise().unwrap();
                    ctx.spawn(async move {
                        resolve.call::<_, ()>((123,)).unwrap();
                    });
                    promise.into_future::<i32>().await.unwrap()
                })?;
                assert_eq!(chained.finish::<i32>()?, 123);

                let rejected = Promise::wrap_future(&ctx, async move {
                    let rejected: Promise = ctx.eval("Promise.reject('bad')").unwrap();
                    rejected.into_future::<i32>().await
                })?;
                assert!(rejected.finish::<i32>().is_err());
                Ok(())
            })
            .expect("with context");
    }
}
