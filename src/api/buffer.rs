//! Public `ArrayBuffer` / `TypedArray` handles mirroring rquickjs.
#![allow(unsafe_code)]

use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::Arc;

use crate::api::{Ctx, Object, Value};
use crate::convert::{FromJs, IntoJs};
use crate::object::{
    ArrayBufferData, ByteBuffer, ObjectKind, TypedArrayData, TypedArrayKind,
};
use crate::runtime::{Error, Result};

/// A contiguous byte region usable as the backing store of an [`ArrayBuffer`].
///
/// # Safety
///
/// The returned pointer must be valid for reads of `len()` bytes for the
/// lifetime of `self`.
pub unsafe trait ArrayBufferSource {
    fn as_ptr(&self) -> *mut u8;
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

macro_rules! impl_array_buffer_source {
    ($($ty:ty),* $(,)?) => {
        $(
            unsafe impl ArrayBufferSource for $ty {
                fn as_ptr(&self) -> *mut u8 {
                    <[u8]>::as_ptr(self) as *mut u8
                }
                fn len(&self) -> usize {
                    <[u8]>::len(self)
                }
            }
        )*
    };
}

impl_array_buffer_source!(Vec<u8>, Box<[u8]>, Arc<[u8]>, Arc<Vec<u8>>);

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum AsSliceError {
    BufferUsed,
    InvalidAlignment,
}

impl fmt::Display for AsSliceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AsSliceError::BufferUsed => write!(f, "Buffer was already used"),
            AsSliceError::InvalidAlignment => {
                write!(f, "Buffer had a different alignment than was requested")
            }
        }
    }
}

impl std::error::Error for AsSliceError {}

/// Rust representation of a JavaScript `ArrayBuffer` object.
#[derive(Clone)]
pub struct ArrayBuffer<'js>(pub(crate) Object<'js>);

impl<'js> ArrayBuffer<'js> {
    fn from_bytes(ctx: Ctx<'js>, bytes: Vec<u8>) -> Self {
        let raw = ctx.with_realm(|realm| realm.array_buffer_from(bytes));
        Self(Object::from_raw(
            ctx,
            crate::object::Object::from_ref(raw),
        ))
    }

    /// Create an array buffer from vector data.
    pub fn new<T: Copy>(ctx: Ctx<'js>, src: impl Into<Vec<T>>) -> Result<Self> {
        let src: Vec<T> = src.into();
        let size = std::mem::size_of_val(src.as_slice());
        let mut bytes = Vec::with_capacity(size);
        if size > 0 {
            // SAFETY: T is Copy and the source slice stays alive for the copy.
            let raw = unsafe {
                std::slice::from_raw_parts(src.as_ptr() as *const u8, size)
            };
            bytes.extend_from_slice(raw);
        }
        Ok(Self::from_bytes(ctx, bytes))
    }

    /// Create an array buffer from a slice.
    pub fn new_copy<T: Copy>(ctx: Ctx<'js>, src: impl AsRef<[T]>) -> Result<Self> {
        let src = src.as_ref();
        let size = std::mem::size_of_val(src);
        let mut bytes = Vec::with_capacity(size);
        if size > 0 {
            // SAFETY: T is Copy and the source slice stays alive for the copy.
            let raw = unsafe {
                std::slice::from_raw_parts(src.as_ptr() as *const u8, size)
            };
            bytes.extend_from_slice(raw);
        }
        Ok(Self::from_bytes(ctx, bytes))
    }

    fn from_external<S>(
        ctx: Ctx<'js>,
        src: S,
        immutable: bool,
    ) -> Result<Self>
    where
        S: ArrayBufferSource + 'static,
    {
        let len = src.len();
        if len > 4_294_967_295 || len > isize::MAX as usize {
            return Err(Error::message("ArrayBuffer is too large"));
        }
        let bytes = unsafe { std::slice::from_raw_parts(src.as_ptr(), len).to_vec() };
        let owner: std::rc::Rc<dyn std::any::Any> = std::rc::Rc::new(src);
        let raw = ctx.with_realm(|realm| {
            realm.array_buffer_custom(bytes, Some(owner), immutable, true)
        });
        Ok(Self(Object::from_raw(
            ctx,
            crate::object::Object::from_ref(raw),
        )))
    }

    /// Create an `ArrayBuffer` from an owned source.
    pub fn from_source<S>(ctx: Ctx<'js>, src: S) -> Result<Self>
    where
        S: ArrayBufferSource + 'static,
    {
        Self::from_external(ctx, src, false)
    }

    /// Create an `ArrayBuffer` from a shared source.
    pub fn from_source_shared<S>(ctx: Ctx<'js>, src: S) -> Result<Self>
    where
        S: ArrayBufferSource + 'static,
    {
        Self::from_external(ctx, src, false)
    }

    /// Create an immutable `ArrayBuffer` from a source.
    pub fn from_source_immutable<S>(ctx: Ctx<'js>, src: S) -> Result<Self>
    where
        S: ArrayBufferSource + 'static,
    {
        Self::from_external(ctx, src, true)
    }

    /// Get the length of the array buffer in bytes (0 when detached).
    pub fn len(&self) -> usize {
        let object = self.0.raw.to_ref();
        let data = object.borrow();
        match &data.kind {
            ObjectKind::ArrayBuffer(ArrayBufferData { bytes, detached, .. }) => {
                if *detached {
                    0
                } else {
                    bytes.borrow().len()
                }
            }
            _ => 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn bytes_ptr(&self) -> Option<(*const u8, usize)> {
        let object = self.0.raw.to_ref();
        let data = object.borrow();
        match &data.kind {
            ObjectKind::ArrayBuffer(ArrayBufferData {
                bytes, detached, ..
            }) if !*detached => {
                let bytes = bytes.borrow();
                Some((bytes.as_ptr(), bytes.len()))
            }
            _ => None,
        }
    }

    /// Returns the underlying bytes, or `None` when detached.
    ///
    /// # Safety
    /// The returned slice aliases engine memory; no JavaScript may run while
    /// it is alive.
    pub unsafe fn as_bytes(&self) -> Option<&[u8]> {
        let (ptr, len) = self.bytes_ptr()?;
        Some(unsafe { std::slice::from_raw_parts(ptr, len) })
    }

    /// Returns a typed slice if alignment matches and the buffer is live.
    ///
    /// # Safety
    /// The returned slice aliases engine memory; no JavaScript may run while
    /// it is alive.
    pub unsafe fn as_slice<T: TypedArrayItem>(&self) -> std::result::Result<&[T], AsSliceError> {
        let (ptr, len) = self.bytes_ptr().ok_or(AsSliceError::BufferUsed)?;
        if !(ptr as usize).is_multiple_of(std::mem::align_of::<T>()) {
            return Err(AsSliceError::InvalidAlignment);
        }
        let count = len / std::mem::size_of::<T>();
        Ok(unsafe { std::slice::from_raw_parts(ptr.cast::<T>(), count) })
    }

    /// Detach the array buffer, releasing its backing bytes.
    pub fn detach(&mut self) {
        let object = self.0.raw.to_ref();
        let mut data = object.borrow_mut();
        if let ObjectKind::ArrayBuffer(buffer) = &mut data.kind {
            buffer.detached = true;
            buffer.bytes.borrow_mut().clear();
        }
    }

    pub fn as_value(&self) -> Value<'js> {
        self.0.clone().into_value()
    }

    pub fn into_value(self) -> Value<'js> {
        self.0.into_value()
    }

    pub fn from_value(value: Value<'js>) -> Option<Self> {
        let object = value.as_object()?;
        Self::from_object(object)
    }

    pub fn as_object(&self) -> &Object<'js> {
        &self.0
    }

    pub fn into_object(self) -> Object<'js> {
        self.0
    }

    pub fn from_object(object: Object<'js>) -> Option<Self> {
        let raw = object.raw.to_ref();
        let is_buffer = match &raw.borrow().kind {
            ObjectKind::ArrayBuffer(buffer) => !buffer.detached,
            _ => false,
        };
        is_buffer.then_some(Self(object))
    }

    pub fn as_raw(&self) -> Option<NonNull<[u8]>> {
        let (ptr, len) = self.bytes_ptr()?;
        let ptr = NonNull::new(ptr as *mut u8)?;
        Some(NonNull::slice_from_raw_parts(ptr, len))
    }
}

impl<'js> Deref for ArrayBuffer<'js> {
    type Target = Object<'js>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'js> AsRef<Object<'js>> for ArrayBuffer<'js> {
    fn as_ref(&self) -> &Object<'js> {
        &self.0
    }
}

impl<'js> FromJs<'js> for ArrayBuffer<'js> {
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Self::from_value(value)
            .ok_or_else(|| Error::message("cannot convert value to ArrayBuffer"))
    }
}

impl<'js> IntoJs<'js> for ArrayBuffer<'js> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.into_value())
    }
}

/// The trait implemented by Rust element types supported by [`TypedArray`].
pub trait TypedArrayItem: Copy + 'static {
    const CLASS_NAME: &'static str;
    #[doc(hidden)]
    const KIND: TypedArrayKind;
}

macro_rules! typedarray_items {
    ($($class:literal: $type:ty => $kind:ident,)*) => {
        $(
            impl TypedArrayItem for $type {
                const CLASS_NAME: &'static str = $class;
                const KIND: TypedArrayKind = TypedArrayKind::$kind;
            }
        )*
    };
}

typedarray_items! {
    "Int8Array": i8 => Int8,
    "Uint8Array": u8 => Uint8,
    "Int16Array": i16 => Int16,
    "Uint16Array": u16 => Uint16,
    "Int32Array": i32 => Int32,
    "Uint32Array": u32 => Uint32,
    "Float32Array": f32 => Float32,
    "Float64Array": f64 => Float64,
    "BigInt64Array": i64 => BigInt64,
    "BigUint64Array": u64 => BigUint64,
}

/// Element type marker for a `Uint8ClampedArray`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(transparent)]
pub struct U8Clamped(pub u8);

impl TypedArrayItem for U8Clamped {
    const CLASS_NAME: &'static str = "Uint8ClampedArray";
    const KIND: TypedArrayKind = TypedArrayKind::Uint8Clamped;
}

impl From<u8> for U8Clamped {
    fn from(value: u8) -> Self {
        Self(value)
    }
}

impl From<U8Clamped> for u8 {
    fn from(value: U8Clamped) -> Self {
        value.0
    }
}

/// Rust representation of a JavaScript TypedArray.
pub struct TypedArray<'js, T>(pub(crate) Object<'js>, PhantomData<T>);

impl<'js, T> fmt::Debug for TypedArray<'js, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TypedArray").field(&self.0).finish()
    }
}

impl<'js, T> Clone for TypedArray<'js, T> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<'js, T> TypedArray<'js, T> {
    fn data(&self) -> Option<TypedArrayData> {
        let raw = self.0.raw.to_ref();
        let data = raw.borrow();
        match &data.kind {
            ObjectKind::TypedArray(data) => Some((**data).clone()),
            _ => None,
        }
    }

    /// Create a typed array from vector data.
    pub fn new(ctx: Ctx<'js>, src: impl Into<Vec<T>>) -> Result<Self>
    where
        T: TypedArrayItem,
    {
        let buffer = ArrayBuffer::new(ctx, src)?;
        Self::from_arraybuffer(buffer)
    }

    /// Create a typed array from slice data.
    pub fn new_copy(ctx: Ctx<'js>, src: impl AsRef<[T]>) -> Result<Self>
    where
        T: TypedArrayItem,
    {
        let buffer = ArrayBuffer::new_copy(ctx, src)?;
        Self::from_arraybuffer(buffer)
    }

    /// Length in elements.
    pub fn len(&self) -> usize {
        self.data().map(|data| data.length).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn as_value(&self) -> Value<'js> {
        self.0.clone().into_value()
    }

    pub fn into_value(self) -> Value<'js> {
        self.0.into_value()
    }

    pub fn from_value(value: Value<'js>) -> Result<Self>
    where
        T: TypedArrayItem,
    {
        let object = value
            .as_object()
            .ok_or_else(|| Error::message("value is not an object"))?;
        Self::from_object(object)
    }

    pub fn as_object(&self) -> &Object<'js> {
        &self.0
    }

    pub fn into_object(self) -> Object<'js> {
        self.0
    }

    pub fn from_object(object: Object<'js>) -> Result<Self>
    where
        T: TypedArrayItem,
    {
        let matches = {
            let raw = object.raw.to_ref();
            let data = raw.borrow();
            matches!(&data.kind, ObjectKind::TypedArray(array) if array.kind == T::KIND)
        };
        if matches {
            Ok(Self(object, PhantomData))
        } else {
            Err(Error::message(format!(
                "cannot convert object to {}",
                T::CLASS_NAME
            )))
        }
    }

    fn bytes_ptr(&self) -> Option<(*const u8, usize, usize)> {
        let data = self.data()?;
        let byte_length = data.byte_length();
        let bytes = data.bytes.borrow();
        if data.byte_offset + byte_length > bytes.len() {
            return None;
        }
        Some((bytes.as_ptr(), data.byte_offset, byte_length))
    }

    /// Returns the underlying bytes, or `None` when detached.
    ///
    /// # Safety
    /// No JavaScript may run while the returned slice is alive.
    pub unsafe fn as_bytes(&self) -> Option<&[u8]> {
        let (ptr, offset, len) = self.bytes_ptr()?;
        Some(unsafe { std::slice::from_raw_parts(ptr.add(offset), len) })
    }

    pub fn as_raw(&self) -> Option<NonNull<[u8]>> {
        let (ptr, offset, len) = self.bytes_ptr()?;
        let ptr = unsafe { ptr.add(offset) } as *mut u8;
        let ptr = NonNull::new(ptr)?;
        Some(NonNull::slice_from_raw_parts(ptr, len))
    }

    /// Returns the elements as a slice.
    ///
    /// # Panics
    /// Panics if the array is detached or has a different element type.
    ///
    /// # Safety
    /// No JavaScript may run while the returned slice is alive.
    pub unsafe fn as_slice(&self) -> &[T]
    where
        T: TypedArrayItem,
    {
        let data = self
            .data()
            .filter(|data| data.kind == T::KIND)
            .unwrap_or_else(|| panic!("{}", T::CLASS_NAME));
        let (ptr, offset, len) = self
            .bytes_ptr()
            .unwrap_or_else(|| panic!("{}", T::CLASS_NAME));
        let _ = data;
        let ptr = unsafe { ptr.add(offset) };
        assert_eq!(
            (ptr as usize) % std::mem::align_of::<T>(),
            0,
            "typed array is not properly aligned"
        );
        let count = len / std::mem::size_of::<T>();
        unsafe { std::slice::from_raw_parts(ptr.cast::<T>(), count) }
    }

    /// Get the underlying `ArrayBuffer`.
    pub fn arraybuffer(&self) -> Result<ArrayBuffer<'js>> {
        let data = self
            .data()
            .ok_or_else(|| Error::message("not a typed array"))?;
        let object = Object::from_raw(
            self.0.ctx,
            crate::object::Object::from_ref(data.buffer),
        );
        Ok(ArrayBuffer(object))
    }

    /// Create a typed array view over an entire `ArrayBuffer`.
    pub fn from_arraybuffer(arraybuffer: ArrayBuffer<'js>) -> Result<Self>
    where
        T: TypedArrayItem,
    {
        let ctx = arraybuffer.0.ctx;
        let buffer_ref = arraybuffer.0.raw.to_ref();
        let (bytes, buffer_len): (ByteBuffer, usize) = {
            let data = buffer_ref.borrow();
            match &data.kind {
                ObjectKind::ArrayBuffer(ArrayBufferData { bytes, detached, .. }) => {
                    if *detached {
                        return Err(Error::message("ArrayBuffer is detached"));
                    }
                    (bytes.clone(), bytes.borrow().len())
                }
                _ => return Err(Error::message("not an ArrayBuffer")),
            }
        };
        let width = std::mem::size_of::<T>().max(1);
        if buffer_len % width != 0 {
            return Err(Error::message(format!(
                "byte length is not a multiple of {}",
                width
            )));
        }
        let length = buffer_len / width;
        let data = TypedArrayData {
            kind: T::KIND,
            buffer: buffer_ref,
            bytes,
            byte_offset: 0,
            length,
        };
        let raw = ctx.with_realm(|realm| realm.typed_array(data));
        Ok(Self(
            Object::from_raw(ctx, crate::object::Object::from_ref(raw)),
            PhantomData,
        ))
    }
}

impl<'js, T> Deref for TypedArray<'js, T> {
    type Target = Object<'js>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'js, T> AsRef<Object<'js>> for TypedArray<'js, T> {
    fn as_ref(&self) -> &Object<'js> {
        &self.0
    }
}

impl<'js, T> TryFrom<TypedArray<'js, T>> for ArrayBuffer<'js> {
    type Error = Error;

    fn try_from(value: TypedArray<'js, T>) -> Result<Self> {
        value.arraybuffer()
    }
}

impl<'js, T> TryFrom<ArrayBuffer<'js>> for TypedArray<'js, T>
where
    T: TypedArrayItem,
{
    type Error = Error;

    fn try_from(value: ArrayBuffer<'js>) -> Result<Self> {
        Self::from_arraybuffer(value)
    }
}

impl<'js, T> FromJs<'js> for TypedArray<'js, T>
where
    T: TypedArrayItem,
{
    fn from_js(_ctx: &Ctx<'js>, value: Value<'js>) -> Result<Self> {
        Self::from_value(value)
    }
}

impl<'js, T> IntoJs<'js> for TypedArray<'js, T> {
    fn into_js(self, _ctx: &Ctx<'js>) -> Result<Value<'js>> {
        Ok(self.into_value())
    }
}

impl<'js> Object<'js> {
    pub fn is_array_buffer(&self) -> bool {
        let raw = self.raw.to_ref();
        matches!(raw.borrow().kind, ObjectKind::ArrayBuffer(_))
    }

    pub fn as_array_buffer(&self) -> Option<ArrayBuffer<'js>> {
        ArrayBuffer::from_object(self.clone())
    }

    pub fn is_typed_array<T: TypedArrayItem>(&self) -> bool {
        let raw = self.raw.to_ref();
        let data = raw.borrow();
        matches!(&data.kind, ObjectKind::TypedArray(array) if array.kind == T::KIND)
    }

    pub fn as_typed_array<T: TypedArrayItem>(&self) -> Option<TypedArray<'js, T>> {
        self.is_typed_array::<T>()
            .then(|| TypedArray(self.clone(), PhantomData))
    }
}

impl<'js> Value<'js> {
    pub fn is_array_buffer(&self) -> bool {
        self.as_object()
            .is_some_and(|object| object.is_array_buffer())
    }

    pub fn as_array_buffer(&self) -> Option<ArrayBuffer<'js>> {
        let object = self.as_object()?;
        ArrayBuffer::from_object(object)
    }

    pub fn into_array_buffer(self) -> Option<ArrayBuffer<'js>> {
        self.as_array_buffer()
    }

    pub fn is_typed_array<T: TypedArrayItem>(&self) -> bool {
        self.as_object()
            .is_some_and(|object| object.is_typed_array::<T>())
    }

    pub fn as_typed_array<T: TypedArrayItem>(&self) -> Option<TypedArray<'js, T>> {
        self.as_object()?.as_typed_array::<T>()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{Context, Runtime};

    #[test]
    fn array_buffer_api() {
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let val: ArrayBuffer = ctx
                .eval("new Int8Array([0, -5, 1, 11]).buffer")
                .unwrap();
            assert_eq!(val.len(), 4);
            assert_eq!(
                unsafe { val.as_slice::<i8>() }.unwrap(),
                &[0i8, -5, 1, 11]
            );
            let val = ArrayBuffer::new(ctx, [-1i8, 0, 22, 5]).unwrap();
            ctx.globals().set("a", val).unwrap();
            let res: i32 = ctx
                .eval(
                    r#"
                    let v = new Int8Array(a);
                    v.length != 4 ? 1 :
                    v[0] != -1 ? 2 :
                    v[1] != 0 ? 3 :
                    v[2] != 22 ? 4 :
                    v[3] != 5 ? 5 : 0
                    "#,
                )
                .unwrap();
            assert_eq!(res, 0);
            let copy = ArrayBuffer::new_copy(ctx, [1u8, 2, 3, 4]).unwrap();
            assert_eq!(unsafe { copy.as_bytes() }.unwrap(), &[1, 2, 3, 4]);
            let mut detached = copy.clone();
            detached.detach();
            assert_eq!(detached.len(), 0);
            assert!(unsafe { detached.as_bytes() }.is_none());
            let object: Object = ctx.eval("new ArrayBuffer(4)").unwrap();
            assert!(object.is_array_buffer());
            assert!(object.as_array_buffer().is_some());
            let from_source =
                ArrayBuffer::from_source(ctx, std::sync::Arc::<[u8]>::from(&[9u8, 8, 7][..]))
                    .unwrap();
            assert_eq!(unsafe { from_source.as_bytes() }.unwrap(), &[9, 8, 7]);
        });
    }

    #[test]
    fn typed_array_api() {
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let val: TypedArray<i8> = ctx
                .eval("new Int8Array([0, -5, 1, 11])")
                .unwrap();
            assert_eq!(val.len(), 4);
            assert_eq!(unsafe { val.as_slice() }, &[0i8, -5, 1, 11]);
            let val = TypedArray::<i8>::new(ctx, [-1i8, 0, 22, 5]).unwrap();
            ctx.globals().set("v", val).unwrap();
            let res: i32 = ctx
                .eval(
                    r#"
                    v.length != 4 ? 1 :
                    v[0] != -1 ? 2 :
                    v[1] != 0 ? 3 :
                    v[2] != 22 ? 4 :
                    v[3] != 5 ? 5 : 0
                    "#,
                )
                .unwrap();
            assert_eq!(res, 0);
            let val: TypedArray<f32> = ctx
                .eval("new Float32Array([0.5, -5.25, 123.125])")
                .unwrap();
            assert_eq!(val.len(), 3);
            assert_eq!(unsafe { val.as_slice() }, &[0.5f32, -5.25, 123.125]);
            let val = TypedArray::<f32>::new(ctx, [-1.5f32, 0.0, 2.25]).unwrap();
            ctx.globals().set("w", val).unwrap();
            let res: i32 = ctx
                .eval(
                    r#"
                    w.length != 3 ? 1 :
                    w[0] != -1.5 ? 2 :
                    w[1] != 0 ? 3 :
                    w[2] != 2.25 ? 4 : 0
                    "#,
                )
                .unwrap();
            assert_eq!(res, 0);
            let val: TypedArray<u32> = ctx
                .eval("new Uint32Array([0xCAFEDEAD, 0xFEEDBEAD])")
                .unwrap();
            let bytes = unsafe { val.as_bytes() }.unwrap();
            assert_eq!(bytes.len(), 8);
            let object: Object = ctx.eval("new Uint32Array(2)").unwrap();
            assert!(object.is_typed_array::<u32>());
            assert!(!object.is_typed_array::<i32>());
            let clamped: TypedArray<U8Clamped> =
                ctx.eval("new Uint8ClampedArray([0, 300, 11])").unwrap();
            assert_eq!(clamped.len(), 3);
            assert_eq!(
                unsafe { clamped.as_slice() },
                &[U8Clamped(0), U8Clamped(255), U8Clamped(11)]
            );
            let ta = TypedArray::new(ctx, [U8Clamped(1), U8Clamped(2)]).unwrap();
            assert_eq!(unsafe { ta.as_slice() }, &[U8Clamped(1), U8Clamped(2)]);
            assert!(ta.as_object().is_typed_array::<U8Clamped>());
            let big: TypedArray<i64> = ctx.eval("new BigInt64Array([1n, -2n])").unwrap();
            assert_eq!(big.len(), 2);
            assert_eq!(unsafe { big.as_slice() }, &[1i64, -2]);
            let buffer = big.arraybuffer().unwrap();
            assert_eq!(buffer.len(), 16);
            let view: TypedArray<u64> = TypedArray::from_arraybuffer(buffer).unwrap();
            ctx.globals().set("bv", view).unwrap();
            assert_eq!(ctx.eval::<String, _>("String(bv[0])").unwrap(), "1");
        });
    }

    #[test]
    fn bigint_typed_arrays_and_dataview() {
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let ok: bool = ctx
                .eval(
                    r#"
                    const a = new BigInt64Array([1n, -2n, 3n]);
                    a[1] = 9n;
                    const b = new BigUint64Array(2);
                    const dv = new DataView(new ArrayBuffer(16));
                    dv.setBigInt64(0, -2n, true);
                    dv.setBigUint64(8, 123n, false);
                    a.length === 3 && a[0] === 1n && a[1] === 9n &&
                    b[0] === 0n && b[1] === 0n &&
                    dv.getBigInt64(0, true) === -2n &&
                    dv.getBigUint64(8, false) === 123n
                    "#,
                )
                .unwrap();
            assert!(ok);
            let failed: bool = ctx
                .eval(
                    "(() => { try { new BigInt64Array([1n])[0] = 1; return false; } catch (e) { return e.name === 'TypeError'; } })()",
                )
                .unwrap();
            assert!(failed);
        });
    }

    #[test]
    fn external_source_ownership_and_immutable() {
        use std::sync::Arc;

        struct Tracker {
            data: Box<[u8]>,
            drops: Arc<std::sync::atomic::AtomicUsize>,
        }
        // SAFETY: `data` stays alive for the lifetime of `Tracker`.
        unsafe impl ArrayBufferSource for Tracker {
            fn as_ptr(&self) -> *mut u8 {
                self.data.as_ptr()
            }
            fn len(&self) -> usize {
                self.data.len()
            }
        }
        impl Drop for Tracker {
            fn drop(&mut self) {
                self.drops
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }

        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let src = Tracker {
                data: vec![1u8, 2, 3, 4].into_boxed_slice(),
                drops: drops.clone(),
            };
            let ab = ArrayBuffer::from_source(ctx, src).unwrap();
            ctx.globals().set("buf", ab).unwrap();
            assert!(ctx.eval::<(), _>("buf.transfer(8)").is_err());
            assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 0);
            let ab: ArrayBuffer = ctx.globals().get("buf").unwrap();
            assert_eq!(unsafe { ab.as_bytes() }.unwrap(), &[1, 2, 3, 4]);
        });
        drop(ctx);
        drop(runtime);
        assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 1);

        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let arc: Arc<[u8]> = Arc::from(&[1u8, 2, 3, 4][..]);
            let ab = ArrayBuffer::from_source_immutable(ctx, arc).unwrap();
            ctx.globals().set("imb", ab).unwrap();
            let value: u8 = ctx
                .eval(
                    "const arr = new Uint8Array(imb); arr[0] = 99; arr[0]",
                )
                .unwrap();
            assert_eq!(value, 1);
            assert!(
                ctx.eval::<(), _>("new DataView(imb).setUint8(0, 99)")
                    .is_err()
            );
        });
    }

    #[test]
    fn transfer_js() {
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let ok: bool = ctx
                .eval(
                    r#"
                    const b = new Uint8Array([1, 2, 3, 4]).buffer;
                    const grown = b.transfer(8);
                    const grown_ok =
                        grown.byteLength === 8 && new Uint8Array(grown)[7] === 0;
                    const shrunk = grown.transfer(2);
                    b.byteLength === 0 &&
                    grown.byteLength === 0 &&
                    grown_ok &&
                    shrunk.byteLength === 2 &&
                    new Uint8Array(shrunk)[0] === 1 &&
                    new Uint8Array(shrunk)[1] === 2
                    "#,
                )
                .unwrap();
            assert!(ok);
        });
    }

    #[test]
    fn rust_bigint_typed_arrays() {
        let runtime = Runtime::new().unwrap();
        let ctx = Context::full(&runtime).unwrap();
        ctx.with(|ctx| {
            let ta = TypedArray::<i64>::new(ctx, [1i64, -2]).unwrap();
            ctx.globals().set("ta", ta).unwrap();
            let ok: bool = ctx
                .eval(
                    "ta instanceof BigInt64Array && ta[0] === 1n && ta[1] === -2n",
                )
                .unwrap();
            assert!(ok);
            let ta: TypedArray<u64> = ctx.eval("new BigUint64Array([5n])").unwrap();
            assert_eq!(unsafe { ta.as_slice() }, &[5u64]);
        });
    }
}
