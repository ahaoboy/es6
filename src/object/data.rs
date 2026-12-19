//! Exotic object payloads: arrays, typed arrays, dates, regexps,
//! promises, maps and sets. Each corresponds to a `JS_CLASS_*` payload of
//! QuickJS `JSObject` (quickjs.c:1125).
#![allow(unsafe_code, unsafe_op_in_unsafe_fn)]

use super::*;
use indexmap::{IndexMap, IndexSet};
use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::cell::Cell;
use std::hash::Hash;
use std::ptr::{self, NonNull};
use std::rc::Rc;

#[derive(Clone)]
pub struct ArrayData {
    /// Dense elements; `None` marks a hole. QuickJS fast arrays cannot hold
    /// holes and convert to slow property arrays on `delete`, which this
    /// representation models directly.
    pub items: Vec<Option<JsValue>>,
    pub length: usize,
}

impl ArrayData {
    /// Release excess capacity after an array shrinks substantially.
    #[inline]
    pub(crate) fn shrink_if_sparse(&mut self) {
        let len = self.items.len();
        let capacity = self.items.capacity();
        if capacity > 64 && capacity > len.saturating_mul(2) {
            self.items.shrink_to(len.max(16));
        }
    }
}

#[derive(Clone)]
pub struct RegExpData {
    pub source: String,
    pub flags: String,
    pub regex: Rc<regress::Regex>,
}

pub type ByteBuffer = Rc<RefCell<Vec<u8>>>;

#[derive(Clone)]
pub struct ArrayBufferData {
    pub bytes: ByteBuffer,
    pub detached: bool,
    pub immutable: bool,
    /// External backing sources are fixed-size and cannot be resized by
    /// `ArrayBuffer.prototype.transfer`.
    pub external: bool,
    /// Keeps the original external source alive until the buffer is freed.
    pub owner: Option<Rc<dyn std::any::Any>>,
}

#[derive(Clone)]
pub struct DataViewData {
    pub buffer: ObjRef,
    pub bytes: ByteBuffer,
    pub byte_offset: usize,
    pub byte_length: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TypedArrayKind {
    Uint8,
    Uint8Clamped,
    Int8,
    Uint16,
    Int16,
    Uint32,
    Int32,
    Float32,
    Float64,
    BigInt64,
    BigUint64,
}

impl TypedArrayKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Uint8 => "Uint8Array",
            Self::Uint8Clamped => "Uint8ClampedArray",
            Self::Int8 => "Int8Array",
            Self::Uint16 => "Uint16Array",
            Self::Int16 => "Int16Array",
            Self::Uint32 => "Uint32Array",
            Self::Int32 => "Int32Array",
            Self::Float32 => "Float32Array",
            Self::Float64 => "Float64Array",
            Self::BigInt64 => "BigInt64Array",
            Self::BigUint64 => "BigUint64Array",
        }
    }

    pub fn bytes_per_element(self) -> usize {
        match self {
            Self::Uint8 | Self::Uint8Clamped | Self::Int8 => 1,
            Self::Uint16 | Self::Int16 => 2,
            Self::Uint32 | Self::Int32 | Self::Float32 => 4,
            Self::Float64 | Self::BigInt64 | Self::BigUint64 => 8,
        }
    }
}

/// Proxy exotic object payload: target and handler become `None` when revoked.
#[derive(Clone)]
pub struct ProxyData {
    pub target: Option<ObjRef>,
    pub handler: Option<ObjRef>,
    /// Whether the target was callable at creation time, so `typeof` keeps
    /// reporting "function" even after revocation.
    pub callable: bool,
}

impl ProxyData {
    pub fn is_revoked(&self) -> bool {
        self.target.is_none() || self.handler.is_none()
    }
}

#[derive(Clone)]
pub struct TypedArrayData {
    pub kind: TypedArrayKind,
    pub buffer: ObjRef,
    pub bytes: ByteBuffer,
    pub byte_offset: usize,
    pub length: usize,
}

impl TypedArrayData {
    pub fn byte_length(&self) -> usize {
        self.length * self.kind.bytes_per_element()
    }

    pub fn get(&self, index: usize) -> JsValue {
        if index >= self.length {
            return JsValue::Undefined;
        }
        let width = self.kind.bytes_per_element();
        let start = self.byte_offset + index * width;
        let bytes = self.bytes.borrow();
        let Some(slice) = bytes.get(start..start + width) else {
            return JsValue::Undefined;
        };
        match self.kind {
            TypedArrayKind::Uint8 | TypedArrayKind::Uint8Clamped => JsValue::Int(slice[0] as i32),
            TypedArrayKind::Int8 => JsValue::Int(slice[0] as i8 as i32),
            TypedArrayKind::Uint16 => JsValue::Int(u16::from_le_bytes([slice[0], slice[1]]) as i32),
            TypedArrayKind::Int16 => JsValue::Int(i16::from_le_bytes([slice[0], slice[1]]) as i32),
            TypedArrayKind::Uint32 => {
                JsValue::number(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]) as f64)
            }
            TypedArrayKind::Int32 => {
                JsValue::Int(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
            }
            TypedArrayKind::Float32 => {
                JsValue::number(f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]) as f64)
            }
            TypedArrayKind::Float64 => JsValue::number(f64::from_le_bytes([
                slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
            ])),
            TypedArrayKind::BigInt64 => JsValue::BigInt(crate::bigint::BigInt::from_i64(
                i64::from_le_bytes([
                    slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6],
                    slice[7],
                ]),
            )),
            TypedArrayKind::BigUint64 => JsValue::BigInt(crate::bigint::BigInt::from_u64(
                u64::from_le_bytes([
                    slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6],
                    slice[7],
                ]),
            )),
        }
    }

    pub fn set(
        &self,
        realm: &mut crate::runtime::Realm,
        index: usize,
        value: &JsValue,
    ) -> crate::value::JsResult<()> {
        if index >= self.length {
            return Ok(());
        }
        if let ObjectKind::ArrayBuffer(buffer) = &self.buffer.borrow().kind
            && (buffer.detached || buffer.immutable)
        {
            return Ok(());
        }
        let width = self.kind.bytes_per_element();
        let start = self.byte_offset + index * width;
        match self.kind {
            TypedArrayKind::BigInt64 | TypedArrayKind::BigUint64 => {
                let bigint = crate::coerce::to_bigint_conversion(realm, value.clone())?;
                let raw = bigint.to_u64();
                let mut bytes = self.bytes.borrow_mut();
                let Some(slice) = bytes.get_mut(start..start + width) else {
                    return Ok(());
                };
                slice.copy_from_slice(&raw.to_le_bytes());
                return Ok(());
            }
            _ => {}
        }
        let number = crate::vm::to_number(realm, value.clone())?;
        let mut bytes = self.bytes.borrow_mut();
        let Some(slice) = bytes.get_mut(start..start + width) else {
            return Ok(());
        };
        match self.kind {
            TypedArrayKind::Uint8 => slice[0] = crate::vm::to_uint32(number) as u8,
            TypedArrayKind::Uint8Clamped => {
                slice[0] = if number.is_nan() {
                    0
                } else {
                    number.round().clamp(0.0, 255.0) as u8
                }
            }
            TypedArrayKind::Int8 => slice[0] = crate::vm::to_int32(number) as i8 as u8,
            TypedArrayKind::Uint16 => {
                slice.copy_from_slice(&(crate::vm::to_uint32(number) as u16).to_le_bytes())
            }
            TypedArrayKind::Int16 => {
                slice.copy_from_slice(&(crate::vm::to_int32(number) as i16).to_le_bytes())
            }
            TypedArrayKind::Uint32 => {
                slice.copy_from_slice(&crate::vm::to_uint32(number).to_le_bytes())
            }
            TypedArrayKind::Int32 => {
                slice.copy_from_slice(&crate::vm::to_int32(number).to_le_bytes())
            }
            TypedArrayKind::Float32 => slice.copy_from_slice(&(number as f32).to_le_bytes()),
            TypedArrayKind::Float64 => slice.copy_from_slice(&number.to_le_bytes()),
            TypedArrayKind::BigInt64 | TypedArrayKind::BigUint64 => unreachable!(),
        }
        Ok(())
    }

    pub fn values(&self) -> Vec<JsValue> {
        (0..self.length).map(|index| self.get(index)).collect()
    }
}

#[derive(Clone)]
pub struct JsFunction {
    pub name: Rc<str>,
    pub length: u32,
    pub native: Option<NativeFn>,
    /// C-function-data variant: `data_fn` receives the shared `data` cell as
    /// its last argument (quickjs `js_c_function_data`, quickjs.c:6595).
    pub native_data: Option<DataFn>,
    /// Native data cell, allocated lazily only for the `native_data` variant.
    pub data: Option<NativeData>,
    pub def: Option<Rc<FunctionDef>>,
    pub env: Option<EnvRef>,
    pub bound: Option<BoundFunction>,
    pub lexical_this: Option<JsValue>,
    pub instance_init: Option<Rc<FunctionDef>>,
    /// True for a derived class constructor: its field initializer runs after
    /// `super()`, not before the constructor body.
    pub has_super: bool,
    /// Lazily created `.prototype` object. QuickJS materializes the prototype
    /// when the function object is built; most closures are never used as
    /// constructors, so creating it on first access removes an allocation and
    /// two property insertions from every closure creation.
    pub prototype: GcRefCell<Option<ObjRef>>,
}

impl JsFunction {
    /// Whether this function can carry a `.prototype` object
    /// (ES2022 10.2.5 `MakeConstructor` applies to normal functions).
    pub fn is_constructable(&self) -> bool {
        self.bound.is_none()
            && self.native_data.is_none()
            && self
                .def
                .as_ref()
                .is_some_and(|def| !def.is_arrow && !def.is_async && !def.is_generator)
    }
}

/// Shared, reference-counted function payload. Function creation is one of
/// the hottest allocation paths in the VM, so released boxes are pooled
/// instead of going back through the system allocator on every closure.
#[repr(C)]
struct FunctionBox {
    strong: Cell<u32>,
    value: JsFunction,
}

const MAX_POOLED_FUNCTIONS: usize = 1 << 12;

struct FunctionPool(std::cell::UnsafeCell<Vec<*mut FunctionBox>>);

impl Drop for FunctionPool {
    fn drop(&mut self) {
        let entries = self.0.get_mut();
        for entry in entries.drain(..) {
            unsafe { dealloc(entry as *mut u8, Layout::new::<FunctionBox>()) };
        }
    }
}

thread_local! {
    static FUNCTION_POOL: FunctionPool = const {
        FunctionPool(std::cell::UnsafeCell::new(Vec::new()))
    };
}

pub(crate) fn trim_function_pool() {
    let _ = FUNCTION_POOL.try_with(|pool| unsafe {
        let entries = &mut *pool.0.get();
        for entry in entries.drain(..) {
            dealloc(entry as *mut u8, Layout::new::<FunctionBox>());
        }
    });
}

pub struct FunctionRef(NonNull<FunctionBox>);

impl FunctionRef {
    #[inline]
    pub fn new(value: JsFunction) -> Self {
        let layout = Layout::new::<FunctionBox>();
        let raw = FUNCTION_POOL
            .try_with(|pool| unsafe {
                let free = &mut *pool.0.get();
                free.pop()
            })
            .ok()
            .flatten()
            .unwrap_or_else(|| {
                let raw = unsafe { alloc(layout) };
                let Some(raw) = NonNull::new(raw.cast::<FunctionBox>()) else {
                    handle_alloc_error(layout);
                };
                raw.as_ptr()
            });
        unsafe {
            (*raw).strong.set(1);
            ptr::write(ptr::addr_of_mut!((*raw).value), value);
        }
        Self(unsafe { NonNull::new_unchecked(raw) })
    }

    pub fn try_unwrap(this: Self) -> Result<JsFunction, Self> {
        unsafe {
            if this.0.as_ref().strong.get() != 1 {
                return Err(this);
            }
        }
        let ptr = this.0.as_ptr();
        // The pool slot is released without dropping the moved-out payload.
        std::mem::forget(this);
        let value = unsafe { ptr::read(ptr::addr_of!((*ptr).value)) };
        unsafe { recycle_function(ptr) };
        Ok(value)
    }
}

#[inline(always)]
unsafe fn recycle_function(ptr: *mut FunctionBox) {
    let recycled = FUNCTION_POOL
        .try_with(|pool| unsafe {
            let free = &mut *pool.0.get();
            if free.len() < MAX_POOLED_FUNCTIONS {
                free.push(ptr);
                true
            } else {
                false
            }
        })
        .unwrap_or(false);
    if !recycled {
        unsafe { dealloc(ptr as *mut u8, Layout::new::<FunctionBox>()) };
    }
}

impl Clone for FunctionRef {
    #[inline(always)]
    fn clone(&self) -> Self {
        unsafe {
            let strong = &(*self.0.as_ptr()).strong;
            strong.set(strong.get() + 1);
        }
        Self(self.0)
    }
}

impl Drop for FunctionRef {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe {
            let ptr = self.0.as_ptr();
            let strong = &(*ptr).strong;
            let count = strong.get() - 1;
            if count != 0 {
                strong.set(count);
                return;
            }
            drop_last_function(ptr);
        }
    }
}

#[cold]
#[inline(never)]
unsafe fn drop_last_function(ptr: *mut FunctionBox) {
    unsafe {
        ptr::drop_in_place(ptr::addr_of_mut!((*ptr).value));
        recycle_function(ptr);
    }
}

impl std::ops::Deref for FunctionRef {
    type Target = JsFunction;

    #[inline(always)]
    fn deref(&self) -> &JsFunction {
        unsafe { &(*self.0.as_ptr()).value }
    }
}

impl AsRef<JsFunction> for FunctionRef {
    #[inline(always)]
    fn as_ref(&self) -> &JsFunction {
        self
    }
}

#[derive(Clone)]
pub struct BoundFunction {
    pub target: JsValue,
    pub this: JsValue,
    pub arguments: Vec<JsValue>,
}

impl JsFunction {
    pub fn native(
        name: &str,
        length: u32,
        function: impl Fn(&mut Realm, &JsValue, &[JsValue]) -> JsResult<JsValue> + 'static,
    ) -> Self {
        Self {
            name: Rc::from(name),
            length,
            native: Some(Rc::new(function)),
            native_data: None,
            data: None,
            def: None,
            env: None,
            bound: None,
            lexical_this: None,
            instance_init: None,
            has_super: false,
            prototype: GcRefCell::new(None),
        }
    }

    pub fn is_native(&self) -> bool {
        self.native.is_some() || self.native_data.is_some()
    }
}

pub enum ResolvedProperty {
    Data {
        value: JsValue,
        writable: bool,
        own: bool,
    },
    Accessor {
        get: Option<JsValue>,
        set: Option<JsValue>,
        own: bool,
    },
    Missing,
}

/// Object kinds. The `Frame`-carrying arms hold QuickJS-internal suspended
/// activations; the `private_interfaces` allowance keeps the frame type
/// crate-internal while the kind enum stays public.
#[allow(private_interfaces)]
/// Hashable value with SameValueZero semantics (ES2022 7.2.11), used as the
/// `Map`/`Set` key: `-0` and `0` collide, all NaNs collide, objects compare
/// by identity, strings by content.
#[derive(Clone)]
pub struct MapKey(pub JsValue);

fn canonical_number_bits(value: f64) -> u64 {
    if value.is_nan() {
        f64::NAN.to_bits()
    } else if value == 0.0 {
        0
    } else {
        value.to_bits()
    }
}

impl std::hash::Hash for MapKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match &self.0 {
            JsValue::Undefined => 0u8.hash(state),
            JsValue::Null => 1u8.hash(state),
            JsValue::Bool(value) => {
                2u8.hash(state);
                value.hash(state);
            }
            JsValue::Int(value) => {
                3u8.hash(state);
                canonical_number_bits(*value as f64).hash(state);
            }
            JsValue::Float(value) => {
                3u8.hash(state);
                canonical_number_bits(*value).hash(state);
            }
            JsValue::String(value) => {
                4u8.hash(state);
                value.hash(state);
            }
            JsValue::Symbol(value) => {
                5u8.hash(state);
                value.hash(state);
            }
            JsValue::BigInt(value) => {
                6u8.hash(state);
                value.hash(state);
            }
            JsValue::Object(value) => {
                7u8.hash(state);
                (value.as_ref() as *const GcRefCell<ObjectData> as usize).hash(state);
            }
        }
    }
}

impl PartialEq for MapKey {
    fn eq(&self, other: &Self) -> bool {
        crate::coerce::same_value_zero(&self.0, &other.0)
    }
}

impl Eq for MapKey {}

pub type MapMap = IndexMap<MapKey, JsValue, FxBuildHasher>;
pub type SetSet = IndexSet<MapKey, FxBuildHasher>;

#[allow(private_interfaces)]
pub enum ObjectKind {
    Ordinary,
    Proxy(Box<ProxyData>),
    Array(ArrayData),
    Function(FunctionRef),
    BoxedString(crate::string::JsString),
    BoxedNumber(f64),
    BoxedBool(bool),
    BoxedBigInt(crate::bigint::BigInt),
    Date(f64),
    #[cfg(feature = "intl")]
    IntlDateTimeFormat(Box<IntlDateTimeFormatData>),
    RegExp(Rc<RegExpData>),
    Iterator {
        items: Vec<JsValue>,
        index: usize,
    },
    /// Lazy array iterator, the equivalent of QuickJS'
    /// `JS_CLASS_ARRAY_ITERATOR`: reads elements from the live array on
    /// every `next` (ES2022 23.1.5.1).
    ArrayIterator {
        array: ObjRef,
        index: usize,
        entries: bool,
    },
    /// Lazy string iterator over UTF-16 code units (ES2022 23.1.5.2.1).
    StringIterator {
        text: crate::string::JsString,
        index: usize,
    },
    Map(Box<MapMap>),
    Set(Box<SetSet>),
    /// Weak collections: entries die with their keys (ES2022 25.3/25.4).
    /// Keys are weak references, so the GC prunes dead entries; values stay
    /// strongly held while the key lives, like QuickJS' weak ref lists.
    WeakMap(WeakObjectMap),
    WeakSet(WeakObjectSet),
    Promise(Box<PromiseData>),
    ArrayBuffer(ArrayBufferData),
    DataView(Box<DataViewData>),
    TypedArray(Box<TypedArrayData>),
    /// Suspended `async` frame, the equivalent of the QuickJS `JSAsyncFunction`
    /// object that owns the suspended stack (`JSStackFrame.cur_gc_obj`,
    /// quickjs.c:442). Storing it in an object keeps the whole suspended frame
    /// visible to the GC.
    AsyncFrame(Option<Box<crate::vm::Frame>>),
    /// Generator object: the bytecode function plus its suspended frame,
    /// the equivalent of QuickJS `JS_CLASS_GENERATOR` (quickjs.c:20871
    /// `OP_yield` suspension).
    Generator(Box<GeneratorData>),
    Error,
}

/// Generator bookkeeping (ES2022 27.5.1): the function, the creation-time
/// receiver and arguments, and the suspended activation.
pub struct GeneratorData {
    /// Owned copy: a generator and its function object must each hold their
    /// own references, since the collector subtracts one reference per
    /// heap object that reaches a child.
    pub function: JsFunction,
    pub this: JsValue,
    pub arguments: Vec<JsValue>,
    pub state: GeneratorState,
}

/// QuickJS suspends generators by stashing `JSStackFrame.cur_sp/cur_pc`
/// inside the generator object (quickjs.c:20871); the whole `Frame` moves
/// in and out here.
#[allow(private_interfaces)]
pub enum GeneratorState {
    SuspendedStart,
    Executing,
    SuspendedYield(Box<crate::vm::Frame>),
    Completed,
}

impl ObjectKind {
    /// Take the suspended frame out of an async-frame object, like the
    /// async resume path of `JS_CallInternal` (quickjs.c:18093).
    #[inline]
    #[allow(private_interfaces)]
    pub fn take_async_frame(&mut self) -> Option<Box<crate::vm::Frame>> {
        match self {
            ObjectKind::AsyncFrame(frame) => frame.take(),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PromiseState {
    Pending,
    Fulfilled,
    Rejected,
}

/// Suspended async function continuation stored directly in an await reaction.
/// Keeping the frame in the promise reaction avoids allocating an async-frame
/// object and two native handler functions for every `await`.
#[allow(private_interfaces)]
pub struct AwaitReaction {
    pub frame: Box<crate::vm::Frame>,
    pub completion: ObjRef,
}

/// Pending reaction recorded by `then`/`await`. QuickJS keeps the same
/// triple in `JSPromiseReactionData` (quickjs.c, `js_promise_then`).
pub struct PromiseReaction {
    pub on_fulfilled: Option<JsValue>,
    pub on_rejected: Option<JsValue>,
    pub promise: Option<ObjRef>,
    pub await_resume: Option<AwaitReaction>,
}

pub struct PromiseData {
    pub state: PromiseState,
    pub value: JsValue,
    pub reactions: Vec<PromiseReaction>,
    pub handled: bool,
}

impl crate::gc::Trace for JsFunction {
    crate::gc::custom_trace!(this, mark, tracer, {
        if let Some(data) = &this.data {
            mark(data, tracer);
        }
        if let Some(env) = &this.env {
            mark(env, tracer);
        }
        if let Some(bound) = &this.bound {
            mark(bound, tracer);
        }
        if let Some(value) = &this.lexical_this {
            mark(value, tracer);
        }
        mark(&this.prototype, tracer);
    });
}

impl crate::gc::Trace for BoundFunction {
    crate::gc::custom_trace!(this, mark, tracer, {
        mark(&this.target, tracer);
        mark(&this.this, tracer);
        for argument in &this.arguments {
            mark(argument, tracer);
        }
    });
}

impl crate::gc::Trace for ArrayData {
    crate::gc::custom_trace!(this, mark, tracer, {
        for value in this.items.iter().flatten() {
            mark(value, tracer);
        }
    });
}

impl crate::gc::Trace for ArrayBufferData {
    crate::gc::empty_trace!();
}

impl crate::gc::Trace for ProxyData {
    crate::gc::custom_trace!(this, mark, tracer, {
        if let Some(target) = &this.target {
            mark(target, tracer);
        }
        if let Some(handler) = &this.handler {
            mark(handler, tracer);
        }
    });
}

impl crate::gc::Trace for DataViewData {
    crate::gc::custom_trace!(this, mark, tracer, {
        mark(&this.buffer, tracer);
    });
}

impl crate::gc::Trace for TypedArrayData {
    crate::gc::custom_trace!(this, mark, tracer, {
        mark(&this.buffer, tracer);
    });
}

impl crate::gc::Trace for GeneratorData {
    crate::gc::custom_trace!(this, mark, tracer, {
        mark(&this.function, tracer);
        mark(&this.this, tracer);
        for argument in &this.arguments {
            mark(argument, tracer);
        }
        mark(&this.state, tracer);
    });
}

impl crate::gc::Trace for GeneratorState {
    crate::gc::custom_trace!(this, mark, tracer, {
        if let GeneratorState::SuspendedYield(frame) = this {
            mark(&**frame, tracer);
        }
    });
}

impl crate::gc::Trace for PromiseReaction {
    crate::gc::custom_trace!(this, mark, tracer, {
        if let Some(value) = &this.on_fulfilled {
            mark(value, tracer);
        }
        if let Some(value) = &this.on_rejected {
            mark(value, tracer);
        }
        if let Some(promise) = &this.promise {
            mark(promise, tracer);
        }
        if let Some(await_resume) = &this.await_resume {
            mark(&*await_resume.frame, tracer);
            mark(&await_resume.completion, tracer);
        }
    });
}

impl crate::gc::Trace for PromiseData {
    crate::gc::custom_trace!(this, mark, tracer, {
        mark(&this.value, tracer);
        for reaction in &this.reactions {
            mark(reaction, tracer);
        }
    });
}

impl crate::gc::Trace for MapKey {
    crate::gc::custom_trace!(this, mark, tracer, {
        mark(&this.0, tracer);
    });
}

impl crate::gc::Trace for ObjectKind {
    crate::gc::custom_trace!(this, mark, tracer, {
        match this {
            ObjectKind::Array(data) => mark(data, tracer),
            ObjectKind::Proxy(data) => mark(data, tracer),
            ObjectKind::Function(function) => mark(&**function, tracer),
            ObjectKind::Iterator { items, .. } => {
                for value in items {
                    mark(value, tracer);
                }
            }
            ObjectKind::ArrayIterator { array, .. } => mark(array, tracer),
            ObjectKind::Map(map) => {
                for (key, value) in map.iter() {
                    mark(key, tracer);
                    mark(value, tracer);
                }
            }
            ObjectKind::Set(set) => {
                for key in set.iter() {
                    mark(key, tracer);
                }
            }
            // Weak entries are traced from their key (`WeakRefList`), never
            // from the table, so that a value cannot keep its key alive.
            ObjectKind::WeakMap(_) | ObjectKind::WeakSet(_) => {}
            ObjectKind::Promise(data) => mark(&**data, tracer),
            ObjectKind::DataView(data) => mark(data, tracer),
            ObjectKind::TypedArray(data) => mark(data, tracer),
            ObjectKind::AsyncFrame(Some(frame)) => mark(&**frame, tracer),
            ObjectKind::Generator(data) => mark(data, tracer),
            #[cfg(feature = "intl")]
            ObjectKind::IntlDateTimeFormat(_) => {}
            ObjectKind::Ordinary
            | ObjectKind::BoxedString(_)
            | ObjectKind::BoxedNumber(_)
            | ObjectKind::BoxedBool(_)
            | ObjectKind::BoxedBigInt(_)
            | ObjectKind::Date(_)
            | ObjectKind::RegExp(_)
            | ObjectKind::StringIterator { .. }
            | ObjectKind::ArrayBuffer(_)
            | ObjectKind::AsyncFrame(None)
            | ObjectKind::Error => {}
        }
    });
}
#[cfg(feature = "intl")]
pub struct IntlDateTimeFormatData {
    pub(crate) formatter: icu_datetime::DateTimeFormatter<
        icu_datetime::fieldsets::enums::CompositeDateTimeFieldSet,
    >,
    pub(crate) locale: icu_locale::Locale,
    pub(crate) time_zone: jiff::tz::TimeZone,
    pub(crate) time_zone_name: String,
    pub(crate) date_fields: Option<icu_datetime::fieldsets::builder::DateFields>,
    pub(crate) time_precision: Option<icu_datetime::options::TimePrecision>,
    pub(crate) date_style: Option<String>,
    pub(crate) time_style: Option<String>,
    pub(crate) hour12: Option<bool>,
    pub(crate) calendar: String,
    pub(crate) numbering_system: String,
}
