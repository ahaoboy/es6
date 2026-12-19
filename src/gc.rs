//! Reference-counted garbage collection with cycle removal, following
//! QuickJS (`JSGCObjectHeader`, `add_gc_object`, `gc_scan` and
//! `gc_free_cycles`, quickjs.c:7542-7821).
//!
//! Every allocation starts with a [`GcHeader`] holding a reference count, a
//! mark, a kind tag and the links of the heap list. A `Gc<T>` handle is one
//! reference, so acyclic garbage is freed as soon as its last reference goes
//! away, without tracing anything. Only cycles need the collector:
//! [`run_gc`] subtracts every reference held by a heap object once, keeps the
//! objects that are still referenced from outside the heap (and everything
//! they reach), and frees the remainder.
//!
//! The collector temporarily changes reference counts while it walks the
//! heap, so it must never observe an object that is being mutated. A cell
//! that is mutably borrowed therefore defers the collection to the next
//! [`safe_point`], which the interpreter passes at loop back edges, calls and
//! job boundaries.

// The collector necessarily uses pointer-level bookkeeping internally; the
// `Gc`/`GcRefCell` handles keep it encapsulated.
#![allow(unsafe_code, unsafe_op_in_unsafe_fn)]

use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::cell::{Cell, UnsafeCell};
use std::fmt::{self, Debug};
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::ptr::{self, NonNull, drop_in_place};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::object::ObjectData;
use crate::value::{Env, JsValue};

/// Allocation kind: an object cell (`GcRefCell<ObjectData>`).
pub(crate) const KIND_OBJECT: u8 = 1;
/// Allocation kind: a lexical environment (`Env`, with inline slots).
pub(crate) const KIND_ENV: u8 = 2;
/// Allocation kind: a native data cell (`GcRefCell<Vec<JsValue>>`).
pub(crate) const KIND_DATA: u8 = 3;

/// QuickJS' initial `malloc_gc_threshold` (quickjs.c:2381).
const INITIAL_THRESHOLD: usize = 256 * 1024;

/// Number of heaps with a deferred collection. Keeping a global count lets
/// the interpreter's per-call safe point reject the common idle case with a
/// single relaxed atomic load instead of touching the thread-local heap.
static PENDING_SAFE_POINTS: AtomicUsize = AtomicUsize::new(0);

type Raw = *mut GcHeader;

/// Header shared by every allocation, the counterpart of
/// `JSGCObjectHeader` (quickjs.c:404). The list links come first so that a
/// list sentinel can be addressed as a header.
#[repr(C)]
pub struct GcHeader {
    prev: Cell<Raw>,
    next: Cell<Raw>,
    ref_count: Cell<u32>,
    /// `GC_MARK`: 0 outside a collection, 1 for an object whose children
    /// were already decremented.
    mark: Cell<u8>,
    kind: Cell<u8>,
    _pad: [u8; 2],
}

impl GcHeader {
    /// Initialize the header fields except the list links, which
    /// `List::push_back` writes immediately afterwards.
    #[inline(always)]
    unsafe fn init(item: Raw, kind: u8) {
        ptr::write(ptr::addr_of_mut!((*item).ref_count), Cell::new(1));
        ptr::write(ptr::addr_of_mut!((*item).mark), Cell::new(0));
        ptr::write(ptr::addr_of_mut!((*item).kind), Cell::new(kind));
    }

    #[inline(always)]
    fn ref_count(item: Raw) -> u32 {
        unsafe { (*item).ref_count.get() }
    }
}

/// Intrusive circular list with a sentinel, like `list_head`.
#[repr(C)]
struct List {
    prev: Cell<Raw>,
    next: Cell<Raw>,
}

impl List {
    const fn new() -> Self {
        Self {
            prev: Cell::new(ptr::null_mut()),
            next: Cell::new(ptr::null_mut()),
        }
    }

    /// The sentinel is the list itself, addressed as a header.
    #[inline(always)]
    fn head(&self) -> Raw {
        self as *const List as Raw
    }

    unsafe fn init(&mut self) {
        let head = self.head();
        self.prev.set(head);
        self.next.set(head);
    }

    /// `list_add_tail`.
    #[inline(always)]
    unsafe fn push_back(&self, item: Raw) {
        let head = self.head();
        let last = (*head).prev.get();
        (*item).prev.set(last);
        (*item).next.set(head);
        (*last).next.set(item);
        (*head).prev.set(item);
    }

    /// `list_del`. The item stays allocated; only the links are cleared.
    #[inline(always)]
    unsafe fn unlink(item: Raw) {
        let prev = (*item).prev.get();
        let next = (*item).next.get();
        (*prev).next.set(next);
        (*next).prev.set(prev);
    }

    fn iter(&self) -> ListIter {
        ListIter {
            head: self.head(),
            cursor: ptr::null_mut(),
            lazy: true,
        }
    }

    /// `list_for_each_safe`: the successor is read before the loop body, so
    /// the current item may be moved to another list while it is processed.
    fn iter_safe(&self) -> ListIter {
        ListIter {
            head: self.head(),
            cursor: self.next.get(),
            lazy: false,
        }
    }
}

/// Iterates a list, tolerating removal of the current item and (in lazy
/// mode) visiting items appended to the tail during the iteration.
struct ListIter {
    head: Raw,
    /// Lazy mode: last returned item, or null before the first step. The
    /// successor is read after the caller finished with the current item,
    /// like QuickJS' `list_for_each` (`el = el->next`), so items appended to
    /// the tail during the loop body are visited.
    /// Safe mode: next item to return.
    cursor: Raw,
    lazy: bool,
}

impl Iterator for ListIter {
    type Item = Raw;

    fn next(&mut self) -> Option<Raw> {
        if !self.lazy {
            let item = self.cursor;
            if item == self.head {
                return None;
            }
            self.cursor = unsafe { (*item).next.get() };
            return Some(item);
        }
        if self.cursor == self.head {
            return None;
        }
        let item = unsafe {
            if self.cursor.is_null() {
                (*self.head).next.get()
            } else {
                (*self.cursor).next.get()
            }
        };
        if item == self.head {
            self.cursor = self.head;
            return None;
        }
        self.cursor = item;
        Some(item)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    None,
    /// Freeing objects whose reference count reached zero.
    DecRef,
    /// Freeing the cycles found by the collector.
    RemoveCycles,
}

/// Per-thread heap: the QuickJS `JSRuntime` GC state.
struct Heap {
    /// `gc_obj_list`: every live allocation.
    objects: List,
    /// `tmp_obj_list`: objects whose references were all subtracted.
    temp: List,
    /// `gc_zero_ref_count_list` while reference counts are being released.
    zero: UnsafeCell<Vec<Raw>>,
    /// Recycled fixed-size object allocations and small environment frames.
    free_objects: UnsafeCell<Vec<Raw>>,
    free_envs: [UnsafeCell<Vec<Raw>>; 8],
    bytes: Cell<usize>,
    peak: Cell<usize>,
    threshold: Cell<usize>,
    phase: Cell<Phase>,
    /// Number of cells currently mutably borrowed.
    mut_borrows: Cell<u32>,
    /// A collection was requested while a cell was mutably borrowed.
    pending: Cell<bool>,
    collections: Cell<u64>,
    live: [Cell<u32>; 4],
}

impl Heap {
    const fn new() -> Self {
        Self {
            objects: List::new(),
            temp: List::new(),
            zero: UnsafeCell::new(Vec::new()),
            free_objects: UnsafeCell::new(Vec::new()),
            free_envs: [
                const { UnsafeCell::new(Vec::new()) },
                const { UnsafeCell::new(Vec::new()) },
                const { UnsafeCell::new(Vec::new()) },
                const { UnsafeCell::new(Vec::new()) },
                const { UnsafeCell::new(Vec::new()) },
                const { UnsafeCell::new(Vec::new()) },
                const { UnsafeCell::new(Vec::new()) },
                const { UnsafeCell::new(Vec::new()) },
            ],
            bytes: Cell::new(0),
            peak: Cell::new(0),
            threshold: Cell::new(INITIAL_THRESHOLD),
            phase: Cell::new(Phase::None),
            mut_borrows: Cell::new(0),
            pending: Cell::new(false),
            collections: Cell::new(0),
            live: [Cell::new(0), Cell::new(0), Cell::new(0), Cell::new(0)],
        }
    }

    #[inline(always)]
    unsafe fn init(heap: *mut Heap) {
        if (*heap).objects.next.get().is_null() {
            (*heap).objects.init();
            (*heap).temp.init();
        }
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        let object_layout = Layout::new::<GcBox<GcRefCell<ObjectData>>>();
        for item in self.free_objects.get_mut().drain(..) {
            unsafe { dealloc(item as *mut u8, object_layout) };
        }
        for (index, bucket) in self.free_envs.iter_mut().enumerate() {
            let layout = env_layout(index + 1);
            for item in bucket.get_mut().drain(..) {
                unsafe { dealloc(item as *mut u8, layout) };
            }
        }
    }
}

const MAX_POOLED_OBJECTS: usize = 1 << 13;
const MAX_POOLED_ENVS: usize = 1 << 11;

#[inline(always)]
unsafe fn pop_free_object(heap: *mut Heap) -> Option<Raw> {
    let free = &mut *(*heap).free_objects.get();
    free.pop()
}

#[inline(always)]
unsafe fn recycle_object(heap: *mut Heap, item: Raw) {
    let free = &mut *(*heap).free_objects.get();
    if free.len() < MAX_POOLED_OBJECTS {
        free.push(item);
    } else {
        let layout = Layout::new::<GcBox<GcRefCell<ObjectData>>>();
        dealloc(item as *mut u8, layout);
    }
}

#[inline(always)]
unsafe fn pop_free_env(heap: *mut Heap, len: usize) -> Option<Raw> {
    if len > 8 {
        return None;
    }
    let free = &mut *(*heap).free_envs[len - 1].get();
    free.pop()
}

#[inline(always)]
unsafe fn recycle_env(heap: *mut Heap, item: Raw, len: usize) {
    if len > 8 {
        dealloc(item as *mut u8, env_layout(len));
        return;
    }
    let free = &mut *(*heap).free_envs[len - 1].get();
    if free.len() < MAX_POOLED_ENVS {
        free.push(item);
    } else {
        dealloc(item as *mut u8, env_layout(len));
    }
}

thread_local! {
    static HEAP: HeapCell = const { HeapCell(UnsafeCell::new(Heap::new())) };
}

struct HeapCell(UnsafeCell<Heap>);

/// Raw access to the per-thread heap. All access goes through raw pointers
/// so that releasing an object (which runs destructors) can re-enter the
/// collector without any outstanding `&mut Heap`.
#[inline(always)]
fn heap() -> *mut Heap {
    HEAP.with(|cell| {
        let heap = cell.0.get();
        unsafe {
            Heap::init(heap);
        }
        heap
    })
}

/// Allocation layout of a kind, for releasing the memory.
#[inline]
unsafe fn layout_of(item: Raw) -> Layout {
    match (*item).kind.get() {
        KIND_OBJECT => Layout::new::<GcBox<GcRefCell<ObjectData>>>(),
        KIND_ENV => env_layout(env_len(item)),
        _ => Layout::new::<GcBox<GcRefCell<Vec<JsValue>>>>(),
    }
}

/// Drop the payload of an allocation. Children released here re-enter
/// [`release`]; outside a collection they are freed iteratively through the
/// zero list, which keeps long chains of garbage off the native stack.
#[inline]
unsafe fn drop_content(item: Raw) {
    let value = item.add(1);
    match (*item).kind.get() {
        KIND_OBJECT => drop_in_place(value as *mut GcRefCell<ObjectData>),
        KIND_ENV => drop_in_place(value as *mut Env),
        _ => drop_in_place(value as *mut GcRefCell<Vec<JsValue>>),
    }
}

unsafe fn dealloc_box(heap: *mut Heap, item: Raw, layout: Layout) {
    (*heap).bytes.set((*heap).bytes.get() - layout.size());
    let kind = (*item).kind.get();
    let live = (*heap).live[kind as usize].get();
    (*heap).live[kind as usize].set(live.saturating_sub(1));
    match kind {
        KIND_OBJECT => recycle_object(heap, item),
        KIND_ENV => {
            let base = size_of::<GcBox<Env>>();
            let slots = (layout.size() - base) / size_of::<JsValue>() + 1;
            recycle_env(heap, item, slots);
        }
        _ => dealloc(item as *mut u8, layout),
    }
}

#[inline(always)]
unsafe fn push_zero(heap: *mut Heap, item: Raw) {
    (*((*heap).zero.get())).push(item);
}

/// Release the reference of a dropped handle. `item` is left in a valid
/// state when a collection is running; its cycles are freed by the
/// collector itself.
#[inline(always)]
unsafe fn release(item: Raw) {
    let count = GcHeader::ref_count(item);
    if count != 1 {
        debug_assert!(
            count > 1,
            "reference count underflow: an object was released twice"
        );
        (*item).ref_count.set(count.wrapping_sub(1));
        return;
    }
    (*item).ref_count.set(0);
    release_last(item);
}

#[cold]
#[inline(never)]
unsafe fn release_last(item: Raw) {
    let heap = heap();
    match (*heap).phase.get() {
        Phase::None => free_zero_refcount(heap, item),
        Phase::DecRef => push_zero(heap, item),
        // The reference from the dying object was already subtracted by
        // `gc_decref`; the collector frees every member of the cycle.
        Phase::RemoveCycles => {}
    }
}

/// `free_zero_refcount`: free a chain of garbage breadth-first.
unsafe fn free_zero_refcount(heap: *mut Heap, first: Raw) {
    const OBJECT_LAYOUT: Layout = Layout::new::<GcBox<GcRefCell<ObjectData>>>();
    const DATA_LAYOUT: Layout = Layout::new::<GcBox<GcRefCell<Vec<JsValue>>>>();
    (*heap).phase.set(Phase::DecRef);
    let mut item = first;
    loop {
        let kind = (*item).kind.get();
        let (layout, env_slots) = match kind {
            KIND_OBJECT => (OBJECT_LAYOUT, 0),
            KIND_ENV => {
                let env = &*(item.add(1) as *const Env);
                let slots = env.len();
                (env_layout(slots), slots)
            }
            _ => (DATA_LAYOUT, 0),
        };
        List::unlink(item);
        drop_content(item);
        (*heap).bytes.set((*heap).bytes.get() - layout.size());
        let kind_index = kind as usize;
        let live = (*heap).live[kind_index].get();
        (*heap).live[kind_index].set(live.saturating_sub(1));
        match kind {
            KIND_OBJECT => recycle_object(heap, item),
            KIND_ENV => recycle_env(heap, item, env_slots),
            _ => dealloc(item as *mut u8, layout),
        }
        let next = {
            let queue = &mut *(*heap).zero.get();
            queue.pop()
        };
        let Some(next) = next else {
            break;
        };
        item = next;
    }
    (*heap).phase.set(Phase::None);
}

/// A GC allocation: header followed by the value.
#[repr(C)]
pub struct GcBox<T> {
    pub(crate) header: GcHeader,
    pub(crate) value: T,
}

/// A root type of the closed set of GC allocations. The collector dispatches
/// on `KIND` to trace and release the payload, so no allocation carries a
/// vtable.
///
/// # Safety
///
/// `KIND` must describe `Self` exactly as [`drop_content`] and
/// [`layout_of`] expect.
pub unsafe trait GcType: Trace {
    const KIND: u8;
}

unsafe impl GcType for GcRefCell<ObjectData> {
    const KIND: u8 = KIND_OBJECT;
}

unsafe impl GcType for GcRefCell<Vec<JsValue>> {
    const KIND: u8 = KIND_DATA;
}

#[derive(Clone, Copy)]
enum TraceMode {
    DecRef,
    IncRef,
    IncRefDying,
}

/// A tracing visitor: applies one operation to every child header. The
/// operation is encoded as a small enum instead of a boxed closure so the
/// collector's hot child-walk has no indirect call per edge.
pub struct Tracer<'a> {
    heap: *mut Heap,
    mode: TraceMode,
    _marker: PhantomData<&'a mut Heap>,
}

impl<'a> Tracer<'a> {
    #[inline(always)]
    unsafe fn new(heap: *mut Heap, mode: TraceMode) -> Self {
        Self {
            heap,
            mode,
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    pub fn visit(&mut self, child: Raw) {
        unsafe {
            match self.mode {
                TraceMode::DecRef => decref_child(self.heap, child),
                TraceMode::IncRef => incref_child(self.heap, child),
                TraceMode::IncRefDying => {
                    (*child).ref_count.set(GcHeader::ref_count(child) + 1);
                }
            }
        }
    }
}

/// Trace one GC-visible child.
#[inline]
pub(crate) fn trace_child<T: Trace + ?Sized>(value: &T, tracer: &mut Tracer) {
    value.trace(tracer);
}

/// A type that owns references into the GC heap.
///
/// Implementations must visit every `Gc` reachable from `self` exactly once.
/// The closed allocation kinds are checked through the unsafe [`GcType`]
/// contract, so safe code cannot introduce an untraced node into the heap.
pub trait Trace {
    fn trace(&self, tracer: &mut Tracer);
}

pub use crate::{custom_trace, empty_trace};

/// Define [`Trace`] for a type without GC references.
#[macro_export]
macro_rules! empty_trace {
    () => {
        #[inline]
        fn trace(&self, _tracer: &mut $crate::gc::Tracer) {}
    };
}

/// Define [`Trace`] for a type by listing its references. The body calls
/// `mark(reference, tracer)` for every owned `Gc`.
#[macro_export]
macro_rules! custom_trace {
    ($this:ident, $marker:ident, $tracer:ident, $body:expr) => {
        #[inline]
        fn trace(&self, tracer: &mut $crate::gc::Tracer) {
            #[inline(always)]
            fn $marker<T: $crate::gc::Trace + ?Sized>(
                it: &T,
                tracer: &mut $crate::gc::Tracer,
            ) {
                <T as $crate::gc::Trace>::trace(it, tracer);
            }
            let $this = self;
            let $tracer = tracer;
            $body
        }
    };
}

/// `mark_children` (quickjs.c:7585): visit the direct children of one
/// allocation.
#[inline]
unsafe fn mark_children(item: Raw, tracer: &mut Tracer) {
    let value = item.add(1);
    match (*item).kind.get() {
        KIND_OBJECT => (*(value as *const GcRefCell<ObjectData>)).trace(tracer),
        KIND_ENV => (*(value as *const Env)).trace(tracer),
        _ => (*(value as *const GcRefCell<Vec<JsValue>>)).trace(tracer),
    }
}

unsafe fn env_len(item: Raw) -> usize {
    (*(item.add(1) as *const Env)).len()
}

fn env_layout(len: usize) -> Layout {
    let size = size_of::<GcBox<Env>>() + (len.max(1) - 1) * size_of::<JsValue>();
    Layout::from_size_align(size, align_of::<GcBox<Env>>()).expect("environment layout")
}

/// An owned reference to a GC allocation, the `JSValue` payload for objects.
pub struct Gc<T: 'static> {
    ptr: NonNull<GcHeader>,
    marker: PhantomData<Rc<T>>,
}

impl<T: GcType> Gc<T> {
    #[inline]
    pub fn new(value: T) -> Self {
        let layout = Layout::new::<GcBox<T>>();
        unsafe {
            // SAFETY: `layout` has a non-zero size.
            let heap = heap();
            let item = if T::KIND == KIND_OBJECT {
                match pop_free_object(heap) {
                    Some(item) => item,
                    None => {
                        let item = alloc(layout) as Raw;
                        if item.is_null() {
                            handle_alloc_error(layout);
                        }
                        item
                    }
                }
            } else {
                let item = alloc(layout) as Raw;
                if item.is_null() {
                    handle_alloc_error(layout);
                }
                item
            };
            GcHeader::init(item, T::KIND);
            ptr::write(item.add(1) as *mut T, value);
            (*heap).objects.push_back(item);
            (*heap).bytes.set((*heap).bytes.get() + layout.size());
            let kind = T::KIND as usize;
            (*heap).live[kind].set((*heap).live[kind].get() + 1);
            if (*heap).bytes.get() > (*heap).threshold.get() {
                trigger_gc(heap);
            }
            Self::from_header(item)
        }
    }
}

impl Gc<Env> {
    /// Allocate an environment with `len` inline slots, all `undefined`.
    pub(crate) fn alloc_env(len: usize, parent: Option<Gc<Env>>) -> Self {
        let len = len.max(1);
        let layout = env_layout(len);
        unsafe {
            // SAFETY: `layout` has a non-zero size.
            let heap = heap();
            let item = match pop_free_env(heap, len) {
                Some(item) => item,
                None => {
                    let item = alloc(layout) as Raw;
                    if item.is_null() {
                        handle_alloc_error(layout);
                    }
                    item
                }
            };
            GcHeader::init(item, KIND_ENV);
            let value = item.add(1) as *mut Env;
            ptr::write(
                value,
                Env {
                    parent,
                    len: Cell::new(len as u32),
                    first: UnsafeCell::new(JsValue::Undefined),
                },
            );
            let slots = value.add(1) as *mut JsValue;
            for index in 1..len {
                ptr::write(slots.add(index - 1), JsValue::Undefined);
            }
            (*heap).objects.push_back(item);
            (*heap).bytes.set((*heap).bytes.get() + layout.size());
            (*heap).live[KIND_ENV as usize].set((*heap).live[KIND_ENV as usize].get() + 1);
            if (*heap).bytes.get() > (*heap).threshold.get() {
                trigger_gc(heap);
            }
            Self::from_header(item)
        }
    }
}

impl<T: 'static> Gc<T> {
    #[inline(always)]
    fn from_header(item: Raw) -> Self {
        Self {
            ptr: unsafe { NonNull::new_unchecked(item) },
            marker: PhantomData,
        }
    }

    #[inline(always)]
    fn header(&self) -> Raw {
        self.ptr.as_ptr()
    }

    /// `true` when both handles reference the same allocation.
    #[inline(always)]
    pub fn ptr_eq(this: &Self, other: &Self) -> bool {
        this.ptr == other.ptr
    }

    /// Number of references to the allocation (QuickJS `JS_GetRefCount`).
    pub fn ref_count(this: &Self) -> u32 {
        GcHeader::ref_count(this.header())
    }
}

impl<T: 'static> Clone for Gc<T> {
    #[inline(always)]
    fn clone(&self) -> Self {
        unsafe {
            let count = self.ptr.as_ref().ref_count.get();
            self.ptr.as_ref().ref_count.set(count.wrapping_add(1));
        }
        Self::from_header(self.header())
    }
}

impl<T: 'static> AsRef<T> for Gc<T> {
    #[inline(always)]
    fn as_ref(&self) -> &T {
        self
    }
}

impl<T: 'static> Deref for Gc<T> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        unsafe {
            debug_assert!(self.ptr.as_ref().ref_count.get() > 0);
            &*((self.ptr.as_ptr().add(1)) as *const T)
        }
    }
}

impl<T: 'static> Drop for Gc<T> {
    #[inline(always)]
    fn drop(&mut self) {
        unsafe {
            release(self.header());
        }
    }
}

impl<T: 'static> Trace for Gc<T> {
    #[inline(always)]
    fn trace(&self, tracer: &mut Tracer) {
        tracer.visit(self.header());
    }
}

impl<T: fmt::Debug + 'static> fmt::Debug for Gc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

/// Allocate a traced object cell.
pub(crate) fn allocate_object(data: ObjectData) -> crate::object::ObjRef {
    Gc::new(GcRefCell::new(data))
}

/// Next collection threshold: 1.5x the live heap, but always leave at least
/// the initial amount of allocation headroom so small live heaps do not
/// collect every few dozen temporary objects.
#[inline(always)]
fn next_gc_threshold(bytes: usize) -> usize {
    bytes.saturating_add((bytes / 2).max(INITIAL_THRESHOLD))
}

/// `js_trigger_gc` (quickjs.c:1702): collect when the heap outgrew its
/// threshold, or ask for a collection at the next safe point.
#[cold]
#[inline(never)]
unsafe fn trigger_gc(heap: *mut Heap) {
    if (*heap).mut_borrows.get() == 0 && (*heap).phase.get() == Phase::None {
        run_cycle_collector(heap);
        let bytes = (*heap).bytes.get();
        (*heap).threshold.set(next_gc_threshold(bytes));
    } else {
        request_gc(heap);
    }
}

#[inline(always)]
unsafe fn request_gc(heap: *mut Heap) {
    if !(*heap).pending.replace(true) {
        PENDING_SAFE_POINTS.fetch_add(1, Ordering::Relaxed);
    }
}

#[inline(always)]
unsafe fn clear_pending_gc(heap: *mut Heap) {
    if (*heap).pending.replace(false) {
        PENDING_SAFE_POINTS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Interpreter safe point: run a collection that was deferred because a
/// cell was mutably borrowed. Costs one relaxed load when idle.
#[inline(always)]
pub(crate) fn safe_point() {
    if PENDING_SAFE_POINTS.load(Ordering::Relaxed) == 0 {
        return;
    }
    unsafe {
        let heap = heap();
        if (*heap).pending.get() && (*heap).mut_borrows.get() == 0 {
            collect_at_safe_point(heap);
        }
    }
}

#[cold]
#[inline(never)]
unsafe fn collect_at_safe_point(heap: *mut Heap) {
    clear_pending_gc(heap);
    if (*heap).phase.get() == Phase::None {
        run_cycle_collector(heap);
        let bytes = (*heap).bytes.get();
        (*heap).threshold.set(next_gc_threshold(bytes));
    }
}

/// `JS_RunGC` (quickjs.c:7810): free the unreachable cycles.
pub fn run_gc() {
    unsafe {
        let heap = heap();
        if (*heap).mut_borrows.get() == 0 && (*heap).phase.get() == Phase::None {
            run_cycle_collector(heap);
        } else {
            request_gc(heap);
        }
    }
}

/// `gc_decref_child` (quickjs.c:7690): subtract one internal reference.
#[inline(always)]
unsafe fn decref_child(heap: *mut Heap, child: Raw) {
    let count = GcHeader::ref_count(child);
    debug_assert!(count > 0, "reference count underflow during collection");
    (*child).ref_count.set(count - 1);
    // Already visited: its own children were subtracted, so it can move to
    // the candidate list right away.
    if count == 1 && (*child).mark.get() == 1 {
        List::unlink(child);
        (*heap).temp.push_back(child);
    }
}

/// `gc_scan_incref_child` (quickjs.c:7722): restore one reference from a
/// live object, reviving the target when that was its last reference.
#[inline(always)]
unsafe fn incref_child(heap: *mut Heap, child: Raw) {
    let count = GcHeader::ref_count(child);
    (*child).ref_count.set(count + 1);
    if count == 0 {
        List::unlink(child);
        (*heap).objects.push_back(child);
        (*child).mark.set(0);
    }
}

/// `JS_RunGC`: the three passes of `gc_decref`, `gc_scan` and
/// `gc_free_cycles` (quickjs.c:7700-7808).
unsafe fn run_cycle_collector(heap: *mut Heap) {
    (*heap).collections.set((*heap).collections.get() + 1);

    // Pass 1: subtract every reference held by a heap object. Objects left
    // without references are the candidates; nothing external reaches them.
    let mut tracer = Tracer::new(heap, TraceMode::DecRef);
    for item in (*heap).objects.iter_safe() {
        mark_children(item, &mut tracer);
        (*item).mark.set(1);
        if GcHeader::ref_count(item) == 0 {
            List::unlink(item);
            (*heap).temp.push_back(item);
        }
    }

    // Pass 2: put back the references held by the survivors. A revived
    // candidate moves to the tail of the object list and is scanned too, so
    // everything reachable from a survivor keeps its true reference count.
    let mut tracer = Tracer::new(heap, TraceMode::IncRef);
    for item in (*heap).objects.iter() {
        (*item).mark.set(0);
        mark_children(item, &mut tracer);
    }
    let mut tracer = Tracer::new(heap, TraceMode::IncRefDying);
    let mut dead: Vec<(Raw, Layout)> = Vec::new();
    for item in (*heap).temp.iter() {
        mark_children(item, &mut tracer);
        dead.push((item, layout_of(item)));
    }

    // Pass 3: free the cycles. References released by dying objects are
    // already subtracted, and their memory stays valid until every payload
    // has been dropped, because other dying objects still point at them.
    (*heap).phase.set(Phase::RemoveCycles);
    let mut released: Vec<(Raw, Layout)> = Vec::with_capacity(dead.len());
    for (item, layout) in dead {
        List::unlink(item);
        drop_content(item);
        released.push((item, layout));
    }
    (*heap).phase.set(Phase::None);
    for (item, layout) in released {
        dealloc_box(heap, item, layout);
    }
}

/// Release every recycled allocation back to the system allocator. Called
/// when a realm is torn down so a finished runtime does not keep pooled memory.
pub(crate) fn trim_pools() {
    unsafe {
        let heap = heap();
        let object_layout = Layout::new::<GcBox<GcRefCell<ObjectData>>>();
        let objects = std::mem::take(&mut *(*heap).free_objects.get());
        for item in objects {
            dealloc(item as *mut u8, object_layout);
        }
        for (index, bucket) in (*heap).free_envs.iter().enumerate() {
            let layout = env_layout(index + 1);
            let items = std::mem::take(&mut *bucket.get());
            for item in items {
                dealloc(item as *mut u8, layout);
            }
        }
        *(*heap).zero.get() = Vec::new();
    }
    crate::object::trim_function_pool();
}

/// Runs after a realm's fields have been dropped, collecting cycles that
/// belonged to it and clearing runtime-wide caches.
pub(crate) struct RealmCleanup;

impl Drop for RealmCleanup {
    fn drop(&mut self) {
        run_gc();
        crate::object::clear_shape_cache();
        trim_pools();
    }
}

/// Heap statistics, the subset of `JSMemoryUsage` that concerns the
/// collector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GcStats {
    /// Live object cells.
    pub objects: usize,
    /// Live lexical environments.
    pub environments: usize,
    /// Live native data cells.
    pub data_cells: usize,
    /// Bytes held by GC allocations (headers and payloads, not the buffers
    /// they own).
    pub heap_bytes: usize,
    /// Largest `heap_bytes` seen on this thread.
    pub peak_bytes: usize,
    /// Cycle collections run on this thread.
    pub collections: u64,
    /// Heap size at which the next automatic collection runs.
    pub gc_threshold: usize,
}

/// Current heap statistics.
pub fn stats() -> GcStats {
    unsafe {
        let heap = heap();
        let bytes = (*heap).bytes.get();
        if bytes > (*heap).peak.get() {
            (*heap).peak.set(bytes);
        }
        GcStats {
            objects: (*heap).live[KIND_OBJECT as usize].get() as usize,
            environments: (*heap).live[KIND_ENV as usize].get() as usize,
            data_cells: (*heap).live[KIND_DATA as usize].get() as usize,
            heap_bytes: bytes,
            peak_bytes: (*heap).peak.get(),
            collections: (*heap).collections.get(),
            gc_threshold: (*heap).threshold.get(),
        }
    }
}

/// `JS_SetGCThreshold` (quickjs.c:2620): heap size that triggers the next
/// automatic collection.
pub fn set_gc_threshold(threshold: usize) {
    unsafe {
        (*heap()).threshold.set(threshold);
    }
}

/// A `RefCell` whose contents are traced by the collector. Mutable borrows
/// are counted per thread so that a collection never observes a cell that is
/// being mutated.
pub struct GcRefCell<T: ?Sized> {
    borrow: Cell<u32>,
    value: UnsafeCell<T>,
}

const WRITING: u32 = u32::MAX;

/// Error returned by [`GcRefCell::try_borrow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorrowError;

/// Error returned by [`GcRefCell::try_borrow_mut`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorrowMutError;

impl<T> GcRefCell<T> {
    /// Create a cell containing `value`.
    pub const fn new(value: T) -> Self {
        Self {
            borrow: Cell::new(0),
            value: UnsafeCell::new(value),
        }
    }

    /// Unwrap the cell, consuming it.
    pub fn into_inner(self) -> T {
        self.value.into_inner()
    }
}

impl<T: ?Sized> GcRefCell<T> {
    #[inline(always)]
    fn is_writing(&self) -> bool {
        self.borrow.get() == WRITING
    }

    /// Immutable borrow; several readers may hold one at a time.
    #[inline(always)]
    #[track_caller]
    pub fn borrow(&self) -> GcRef<'_, T> {
        match self.try_borrow() {
            Ok(value) => value,
            Err(_) => panic!("GcRefCell<T> already mutably borrowed"),
        }
    }

    /// Mutable borrow; exclusive for the life of the guard.
    #[inline(always)]
    #[track_caller]
    pub fn borrow_mut(&self) -> GcRefMut<'_, T> {
        match self.try_borrow_mut() {
            Ok(value) => value,
            Err(_) => panic!("GcRefCell<T> already borrowed"),
        }
    }

    /// Shared reference without changing the borrow counter. Only for
    /// internal VM paths that read a cell between safepoints and never call
    /// back into JavaScript while the reference is alive.
    #[inline(always)]
    pub(crate) fn get_unchecked(&self) -> &T {
        debug_assert!(!self.is_writing(), "GcRefCell is mutably borrowed");
        // SAFETY: callers uphold the no-mutable-borrow contract.
        unsafe { &*self.value.get() }
    }

    /// Exclusive access without registering a GC-deferring mutable borrow.
    /// The callback must not allocate GC cells or call into JavaScript; old
    /// values that may run destructors are handed back to the caller and
    /// dropped after the cell is released.
    #[inline(always)]
    pub(crate) fn with_mut_unchecked<R>(&self, update: impl FnOnce(&mut T) -> R) -> R {
        debug_assert!(
            self.borrow.get() == 0,
            "GcRefCell already borrowed while writing"
        );
        self.borrow.set(WRITING);
        // SAFETY: the callers guarantee exclusive access and no reentry.
        let result = update(unsafe { &mut *self.value.get() });
        self.borrow.set(0);
        result
    }

    /// Immutable borrow, or an error while mutably borrowed.
    #[inline(always)]
    pub fn try_borrow(&self) -> Result<GcRef<'_, T>, BorrowError> {
        let borrow = self.borrow.get();
        if borrow >= WRITING - 1 {
            return Err(BorrowError);
        }
        self.borrow.set(borrow + 1);
        // SAFETY: the cell is not mutably borrowed.
        Ok(unsafe {
            GcRef {
                borrow: &self.borrow,
                value: NonNull::new_unchecked(self.value.get()),
            }
        })
    }

    /// Mutable borrow, or an error while any borrow is active.
    #[inline(always)]
    pub fn try_borrow_mut(&self) -> Result<GcRefMut<'_, T>, BorrowMutError> {
        if self.borrow.get() != 0 {
            return Err(BorrowMutError);
        }
        self.borrow.set(WRITING);
        unsafe {
            let heap = heap();
            let count = (*heap).mut_borrows.get();
            (*heap).mut_borrows.set(count + 1);
        }
        // SAFETY: the borrow flag grants exclusive access.
        Ok(unsafe {
            GcRefMut {
                borrow: &self.borrow,
                value: NonNull::new_unchecked(self.value.get()),
                marker: PhantomData,
            }
        })
    }
}

impl<T: Trace + ?Sized> Trace for GcRefCell<T> {
    #[inline]
    fn trace(&self, tracer: &mut Tracer) {
        debug_assert!(
            !self.is_writing(),
            "a collection observed a mutably borrowed cell"
        );
        if !self.is_writing() {
            // SAFETY: shared access is enough to trace.
            unsafe { (*self.value.get()).trace(tracer) }
        }
    }
}

/// Shared borrow of a [`GcRefCell`].
pub struct GcRef<'a, T: ?Sized> {
    value: NonNull<T>,
    borrow: &'a Cell<u32>,
}

impl<T: ?Sized> Deref for GcRef<'_, T> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        unsafe { self.value.as_ref() }
    }
}

impl<T: ?Sized> Drop for GcRef<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        let borrow = self.borrow.get() - 1;
        self.borrow.set(borrow);
        debug_assert_ne!(borrow, WRITING - 1);
    }
}

impl<T: Debug + ?Sized> fmt::Debug for GcRef<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

/// Exclusive borrow of a [`GcRefCell`].
pub struct GcRefMut<'a, T: ?Sized> {
    value: NonNull<T>,
    borrow: &'a Cell<u32>,
    marker: PhantomData<&'a mut T>,
}

impl<T: ?Sized> Deref for GcRefMut<'_, T> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        unsafe { self.value.as_ref() }
    }
}

impl<T: ?Sized> DerefMut for GcRefMut<'_, T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut T {
        unsafe { self.value.as_mut() }
    }
}

impl<T: ?Sized> Drop for GcRefMut<'_, T> {
    #[inline(always)]
    fn drop(&mut self) {
        self.borrow.set(0);
        unsafe {
            let heap = heap();
            let count = (*heap).mut_borrows.get();
            debug_assert!(count > 0);
            (*heap).mut_borrows.set(count.wrapping_sub(1));
        }
    }
}

impl<T: Debug + ?Sized> fmt::Debug for GcRefMut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: Clone> Clone for GcRefCell<T> {
    fn clone(&self) -> Self {
        Self::new(self.borrow().clone())
    }
}

impl<T: Default> Default for GcRefCell<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

// Tracing of the standard containers the object model is built from.


impl<T: Trace> Trace for Option<T> {
    #[inline]
    fn trace(&self, tracer: &mut Tracer) {
        if let Some(value) = self {
            value.trace(tracer);
        }
    }
}

impl<T: Trace> Trace for Box<T> {
    #[inline]
    fn trace(&self, tracer: &mut Tracer) {
        (**self).trace(tracer);
    }
}

impl<T: Trace> Trace for Vec<T> {
    #[inline]
    fn trace(&self, tracer: &mut Tracer) {
        for value in self {
            value.trace(tracer);
        }
    }
}

impl<T: Trace> Trace for [T] {
    #[inline]
    fn trace(&self, tracer: &mut Tracer) {
        for value in self {
            value.trace(tracer);
        }
    }
}

macro_rules! empty_trace_primitives {
    ($($ty:ty),* $(,)?) => {
        $(
            impl Trace for $ty {
                empty_trace!();
            }
        )*
    };
}

empty_trace_primitives!((), bool, u8, u16, u32, u64, usize, i8, i16, i32, i64, isize, f64);

#[cfg(test)]
mod tests {
    use super::*;

    fn objects() -> usize {
        stats().objects
    }

    fn object(prototype: Option<crate::object::ObjRef>) -> crate::object::ObjRef {
        crate::gc::allocate_object(ObjectData::ordinary(prototype))
    }

    #[test]
    fn reference_counting_finds_acyclic_garbage() {
        let before = objects();
        let root = object(None);
        for _ in 0..3 {
            let child = object(Some(root.clone()));
            assert_eq!(Gc::ref_count(&root), 2);
            drop(child);
            assert_eq!(Gc::ref_count(&root), 1);
        }
        assert_eq!(objects(), before + 1);
        drop(root);
        assert_eq!(objects(), before);
    }

    #[test]
    fn cycle_collector_frees_unreachable_cycles() {
        let before = objects();
        let collections = stats().collections;
        {
            let a = object(None);
            let b = object(Some(a.clone()));
            a.borrow_mut().prototype = Some(b.clone());
            let c = object(Some(a.clone()));
            drop((a, b, c));
        }
        // Nothing is reachable, but the mutual references keep the counts
        // above zero until a collection runs.
        assert_eq!(objects(), before + 2);
        run_gc();
        assert!(stats().collections > collections);
        assert_eq!(objects(), before);
        assert_eq!(stats().heap_bytes, 0);
    }

    #[test]
    fn cycle_collector_keeps_live_cycles() {
        let before = objects();
        let a = object(None);
        let b = object(Some(a.clone()));
        a.borrow_mut().prototype = Some(b.clone());
        let c = object(Some(a.clone()));
        run_gc();
        assert_eq!(objects(), before + 3);
        drop(b);
        drop(c);
        run_gc();
        assert_eq!(objects(), before + 2);
        drop(a);
        run_gc();
        assert_eq!(objects(), before);
    }

    #[test]
    fn collection_is_deferred_while_mutably_borrowed() {
        let before = objects();
        let collections = stats().collections;
        let keeper = object(None);
        let other = object(None);
        let a = object(None);
        let b = object(Some(a.clone()));
        a.borrow_mut().prototype = Some(b.clone());
        drop((a, b));
        {
            let _borrow = keeper.borrow_mut();
            let _another = object(Some(other.clone()));
            drop(other);
            set_gc_threshold(0);
            // A collection would observe the borrowed cell: it is deferred.
            run_gc();
            assert_eq!(stats().collections, collections);
            assert_eq!(objects(), before + 5);
        }
        set_gc_threshold(usize::MAX);
        safe_point();
        assert!(stats().collections > collections);
        assert_eq!(objects(), before + 1);
        drop(keeper);
        assert_eq!(objects(), before);
    }

    #[test]
    fn dropping_last_external_reference_leaves_cycles_for_the_collector() {
        let before = objects();
        let a = object(None);
        let b = object(Some(a.clone()));
        a.borrow_mut().prototype = Some(b.clone());
        drop(b);
        // `a` is still held by the Rust handle; the cycle's two internal
        // references keep both alive until the handle goes away and a
        // collection runs.
        drop(a);
        assert_eq!(objects(), before + 2);
        run_gc();
        assert_eq!(objects(), before);
    }

    #[test]
    fn dropping_runtime_collects_its_cycles() {
        let before = stats();
        {
            let runtime = crate::Runtime::new().unwrap();
            runtime
                .eval("let a = {}; a.self = a; let b = [{}, { a: a }];")
                .unwrap();
        }
        // Realm teardown runs a final collection and releases pooled storage.
        assert_eq!(stats().objects, before.objects);
        assert_eq!(stats().environments, before.environments);
        assert_eq!(stats().heap_bytes, before.heap_bytes);
    }
}
