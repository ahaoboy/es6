#![allow(unsafe_code, unsafe_op_in_unsafe_fn)]

use std::cell::{Cell, UnsafeCell};
use std::fmt;
use std::ptr;
use std::rc::Rc;

use crate::bytecode::FunctionDef;
use crate::gc::{Gc, GcRefCell, Trace, Tracer};
use crate::object::{Function, ObjRef, Object, ObjectData};
use crate::string::JsString;

/// The internal completion type. A JavaScript exception is represented by the
/// thrown value itself, which keeps unwinding allocation-free and makes the VM
/// loop straightforward.
pub type JsResult<T> = std::result::Result<T, JsValue>;

pub type EnvRef = Gc<Env>;

/// Lexical environment frame: the captured variables of one scope. QuickJS
/// allocates a `JSVarRef` per captured variable; here the slots are inline
/// behind the header, sized to the scope, so a closure environment is a
/// single exact-size allocation.
#[repr(C)]
pub struct Env {
    pub parent: Option<EnvRef>,
    pub(crate) len: Cell<u32>,
    /// Slot 0. Slots `1..len` follow inline, so `slots()` is one slice.
    pub(crate) first: UnsafeCell<JsValue>,
}

impl Env {
    /// Environment with `size` slots, all `undefined`.
    pub fn new(size: usize, parent: Option<EnvRef>) -> EnvRef {
        Gc::alloc_env(size, parent)
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        self.len.get() as usize
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Captured slots in scope order.
    #[inline(always)]
    pub fn slots(&self) -> &[JsValue] {
        // SAFETY: `len` slots starting at `first` are initialized for the
        // life of the environment; `UnsafeCell` permits shared access.
        unsafe { std::slice::from_raw_parts(self.first.get(), self.len.get() as usize) }
    }

    /// Overwrite a slot without a borrow; environments are only written
    /// through the compiled variable accesses.
    #[inline(always)]
    pub(crate) fn set_slot(&self, slot: usize, value: JsValue) {
        if slot >= self.len() {
            return;
        }
        // SAFETY: `slot` is in range; the old value is released before the
        // new one is written, so every reference is counted exactly once.
        unsafe {
            let target = self.first.get().add(slot);
            ptr::drop_in_place(target);
            ptr::write(target, value);
        }
    }

    #[inline(always)]
    pub fn get(&self, depth: usize, slot: usize) -> JsValue {
        let mut env = self;
        for _ in 0..depth {
            match &env.parent {
                Some(parent) => env = parent,
                None => return JsValue::Undefined,
            }
        }
        env.slots().get(slot).cloned().unwrap_or(JsValue::Undefined)
    }

    #[inline(always)]
    pub fn set(&self, depth: usize, slot: usize, value: JsValue) {
        let mut env = self;
        for _ in 0..depth {
            match &env.parent {
                Some(parent) => env = parent,
                None => return,
            }
        }
        env.set_slot(slot, value);
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // The inline slots behind `first` are not part of the type, so they
        // are released here before `first` and `parent` drop.
        for slot in 1..self.len() {
            // SAFETY: slots `1..len` are initialized and not aliased.
            unsafe {
                ptr::drop_in_place(self.first.get().add(slot));
            }
        }
    }
}

#[derive(Default)]
pub enum JsValue {
    #[default]
    Undefined,
    Null,
    Bool(bool),
    Int(i32),
    Float(f64),
    String(JsString),
    Symbol(u32),
    Object(ObjRef),
}

impl Clone for JsValue {
    /// Keep the tag check inline at every operand-stack and cache copy.
    /// The derived implementation was emitted as an out-of-line function and
    /// showed up as one of the hottest VM helpers in the profile.
    #[inline(always)]
    fn clone(&self) -> Self {
        match self {
            Self::Undefined => Self::Undefined,
            Self::Null => Self::Null,
            Self::Bool(value) => Self::Bool(*value),
            Self::Int(value) => Self::Int(*value),
            Self::Float(value) => Self::Float(*value),
            Self::String(value) => Self::String(value.clone()),
            Self::Symbol(value) => Self::Symbol(*value),
            Self::Object(value) => Self::Object(value.clone()),
        }
    }
}

impl fmt::Debug for JsValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undefined => write!(f, "undefined"),
            Self::Null => write!(f, "null"),
            Self::Bool(v) => write!(f, "{v}"),
            Self::Int(v) => write!(f, "{v}"),
            Self::Float(v) => write!(f, "{v}"),
            Self::String(v) => write!(f, "\"{v}\""),
            Self::Symbol(v) => write!(f, "Symbol({v})"),
            Self::Object(_) => write!(f, "[object]"),
        }
    }
}

impl JsValue {
    pub fn is_undefined(&self) -> bool {
        matches!(self, Self::Undefined)
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn is_nullish(&self) -> bool {
        matches!(self, Self::Undefined | Self::Null)
    }

    pub fn is_bool(&self) -> bool {
        matches!(self, Self::Bool(_))
    }

    pub fn is_number(&self) -> bool {
        matches!(self, Self::Int(_) | Self::Float(_))
    }

    pub fn is_string(&self) -> bool {
        matches!(self, Self::String(_))
    }

    pub fn is_symbol(&self) -> bool {
        matches!(self, Self::Symbol(_))
    }

    pub fn is_object(&self) -> bool {
        matches!(self, Self::Object(_))
    }

    pub fn is_function(&self) -> bool {
        matches!(self, Self::Object(obj) if obj.borrow().is_function())
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Int(v) => Some(*v as f64),
            Self::Float(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_string(&self) -> Option<JsString> {
        match self {
            Self::String(v) => Some(v.clone()),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<Object> {
        match self {
            Self::Object(obj) => Some(Object::from_ref(obj.clone())),
            _ => None,
        }
    }

    pub fn as_function(&self) -> Option<Function> {
        match self {
            Self::Object(obj) => obj.borrow().function().map(Function::from_ref),
            _ => None,
        }
    }

    pub fn type_of(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Null => "object",
            Self::Bool(_) => "boolean",
            Self::Int(_) | Self::Float(_) => "number",
            Self::String(_) => "string",
            Self::Symbol(_) => "symbol",
            Self::Object(obj) => {
                if obj.borrow().is_function() {
                    "function"
                } else {
                    "object"
                }
            }
        }
    }

    #[inline(always)]
    pub fn number(value: f64) -> Self {
        // Saturating cast round-trip: exact for every integral double in i32
        // range, one multiply-free compare for the rest (NaN/inf/huge all
        // fail the equality test). Negative zero must stay a float: collapsing
        // it into `Int(0)` would lose the sign bit (ES2022 6.1.6.1.3,
        // `Object.is(0, -0)`).
        let integer = value as i32;
        if integer as f64 == value {
            if integer == 0 && value.is_sign_negative() {
                Self::Float(value)
            } else {
                Self::Int(integer)
            }
        } else {
            Self::Float(value)
        }
    }

    pub fn string(value: impl Into<JsString>) -> Self {
        Self::String(value.into())
    }

    pub fn from_function(function: Rc<crate::object::JsFunction>) -> Self {
        Self::Object(Gc::new(GcRefCell::new(ObjectData::new_function(
            function, None,
        ))))
    }

    pub fn from_compiled(def: Rc<FunctionDef>, env: EnvRef) -> Self {
        let function = crate::object::JsFunction {
            name: def.name.clone(),
            length: def.length,
            native: None,
            native_data: None,
            data: None,
            def: Some(def),
            env: Some(env),
            bound: None,
            lexical_this: None,
            instance_init: None,
            has_super: false,
            prototype: GcRefCell::new(None),
        };
        Self::from_function(Rc::new(function))
    }
}

pub trait IntoJs {
    fn into_js(self) -> JsValue;
}

pub trait FromJs: Sized {
    fn from_js(value: JsValue) -> Option<Self>;
}

impl IntoJs for JsValue {
    fn into_js(self) -> JsValue {
        self
    }
}

impl IntoJs for () {
    fn into_js(self) -> JsValue {
        JsValue::Undefined
    }
}

impl IntoJs for bool {
    fn into_js(self) -> JsValue {
        JsValue::Bool(self)
    }
}

impl IntoJs for i32 {
    fn into_js(self) -> JsValue {
        JsValue::Int(self)
    }
}

impl IntoJs for u32 {
    fn into_js(self) -> JsValue {
        JsValue::number(self as f64)
    }
}

impl IntoJs for f64 {
    fn into_js(self) -> JsValue {
        JsValue::number(self)
    }
}

impl IntoJs for &str {
    fn into_js(self) -> JsValue {
        JsValue::string(self)
    }
}

impl IntoJs for String {
    fn into_js(self) -> JsValue {
        JsValue::string(self)
    }
}

impl IntoJs for Object {
    fn into_js(self) -> JsValue {
        JsValue::Object(self.into_ref())
    }
}

impl IntoJs for Function {
    fn into_js(self) -> JsValue {
        JsValue::Object(Gc::new(GcRefCell::new(ObjectData::new_function(
            self.to_ref(),
            None,
        ))))
    }
}

impl<T: IntoJs> IntoJs for Option<T> {
    fn into_js(self) -> JsValue {
        self.map(IntoJs::into_js).unwrap_or(JsValue::Null)
    }
}

impl<T: IntoJs> IntoJs for Vec<T> {
    fn into_js(self) -> JsValue {
        let objects = self.into_iter().map(IntoJs::into_js).collect();
        JsValue::Object(Gc::new(GcRefCell::new(ObjectData::new_array(objects))))
    }
}

impl FromJs for JsValue {
    fn from_js(value: JsValue) -> Option<Self> {
        Some(value)
    }
}

impl FromJs for bool {
    fn from_js(value: JsValue) -> Option<Self> {
        match value {
            JsValue::Bool(v) => Some(v),
            _ => None,
        }
    }
}

impl FromJs for i32 {
    fn from_js(value: JsValue) -> Option<Self> {
        match value {
            JsValue::Int(v) => Some(v),
            JsValue::Float(v) => Some(v as i32),
            _ => None,
        }
    }
}

impl FromJs for f64 {
    fn from_js(value: JsValue) -> Option<Self> {
        value.as_number()
    }
}

impl FromJs for String {
    fn from_js(value: JsValue) -> Option<Self> {
        value.as_string().map(|v| v.to_string())
    }
}

impl FromJs for Object {
    fn from_js(value: JsValue) -> Option<Self> {
        value.as_object()
    }
}

impl FromJs for Function {
    fn from_js(value: JsValue) -> Option<Self> {
        value.as_function()
    }
}

impl Trace for Env {
    #[inline]
    fn trace(&self, tracer: &mut Tracer) {
        self.parent.trace(tracer);
        self.slots().trace(tracer);
    }
}

impl Trace for JsValue {
    #[inline(always)]
    fn trace(&self, tracer: &mut Tracer) {
        if let JsValue::Object(object) = self {
            object.trace(tracer);
        }
    }
}
