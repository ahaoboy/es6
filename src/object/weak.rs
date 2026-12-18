//! Weak references keyed by objects: the storage of `WeakMap` and `WeakSet`,
//! following QuickJS' weak reference records (`JSWeakRefRecord`,
//! quickjs.c:64142).
//!
//! A key owns nothing; it only heads a list of the records that use it. A
//! record is owned by its table, so it is removed as soon as either side
//! dies: the key's destructor clears every record in its list, and the
//! table's destructor unlinks its records from their keys. The collector
//! traces a record's value from the key, which gives the ephemeron semantics
//! of QuickJS' `mark_weak_map_value` (quickjs.c:7569): the value of an entry
//! is kept alive exactly as long as the key.

#![allow(unsafe_code)]

use std::cell::Cell;
use std::ptr;

use hashbrown::HashMap;
use rustc_hash::FxBuildHasher;

use crate::gc::{Trace, Tracer};
use crate::value::JsValue;

use super::ObjRef;

/// One `key -> value` entry, shared between a table and its key's list.
struct WeakRecord {
    /// Address of the key's GC header; identifies the key.
    key: usize,
    /// The table owning this record.
    table: *mut WeakTable,
    value: Option<JsValue>,
    /// Intrusive list of the records of one key. `prev` addresses the link
    /// in front of this record: the key's head, or the previous record's
    /// `next`, which makes unlinking constant time.
    next: *mut WeakRecord,
    prev: *mut *mut WeakRecord,
}

impl WeakRecord {
    /// Detach from the key's list. Runs before the value is released, so a
    /// value that keeps its own key alive cannot reach a dying record.
    unsafe fn unlink(&mut self) {
        unsafe {
            *self.prev = self.next;
            if !self.next.is_null() {
                (*self.next).prev = self.prev;
            }
            self.next = ptr::null_mut();
        }
    }
}

impl Drop for WeakRecord {
    fn drop(&mut self) {
        // SAFETY: a record in a table always has a live key, because the
        // key's destructor removes its records before releasing anything.
        unsafe {
            self.unlink();
        }
    }
}

/// Head of a key's record list. Lives in the key object itself, like
/// `JSObject.first_weak_ref`; the `Cell` allows `set(key, value)` without
/// borrowing the key.
#[derive(Default)]
pub struct WeakRefList(Cell<*mut WeakRecord>);

impl WeakRefList {
    /// Link `record` as the first record of this key.
    ///
    /// Takes a raw pointer so that the key may be mutably borrowed by the
    /// caller that is inserting into a weak collection.
    unsafe fn push_front(list: *const Self, record: *mut WeakRecord) {
        unsafe {
            let head = ptr::addr_of!((*list).0) as *mut *mut WeakRecord;
            (*record).next = (*list).0.get();
            (*record).prev = head;
            if !(*record).next.is_null() {
                (*(*record).next).prev = ptr::addr_of_mut!((*record).next);
            }
            (*list).0.set(record);
        }
    }

    /// Visit the values of every record of this key.
    pub(crate) fn trace(&self, tracer: &mut Tracer) {
        let mut record = self.0.get();
        while !record.is_null() {
            // SAFETY: the list only contains records of live tables.
            unsafe {
                (*record).value.trace(tracer);
                record = (*record).next;
            }
        }
    }

    /// `reset_weak_ref` (quickjs.c:64142): remove every record of this key
    /// from its table, then release the values. The two passes keep a value
    /// destructor from touching the list that is being torn down.
    pub(crate) fn reset(&self) {
        let mut removed: Vec<Box<WeakRecord>> = Vec::new();
        let mut record = self.0.get();
        while !record.is_null() {
            // SAFETY: `record` belongs to the table it points to.
            unsafe {
                let next = (*record).next;
                let table = &mut *(*record).table;
                if let Some(owned) = table.entries.remove(&(*record).key) {
                    removed.push(owned);
                }
                record = next;
            }
        }
        // Each destructor unlinks from this list while it is still valid;
        // the last one leaves the head null.
        drop(removed);
        self.0.set(ptr::null_mut());
    }
}

/// Entries keyed by object identity, with weak keys.
pub struct WeakTable {
    entries: HashMap<usize, Box<WeakRecord>, FxBuildHasher>,
}

impl Default for WeakTable {
    fn default() -> Self {
        Self::new()
    }
}

impl WeakTable {
    pub fn new() -> Self {
        Self {
            entries: HashMap::default(),
        }
    }

    fn key(key: &ObjRef) -> usize {
        key.header_ptr() as usize
    }

    /// The value stored for `key`.
    #[inline]
    pub fn get(&self, key: &ObjRef) -> Option<&JsValue> {
        self.entries
            .get(&Self::key(key))
            .and_then(|record| record.value.as_ref())
    }

    #[inline]
    pub fn contains_key(&self, key: &ObjRef) -> bool {
        self.entries.contains_key(&Self::key(key))
    }

    /// Insert or replace the entry for `key`.
    pub fn insert(&mut self, key: &ObjRef, value: JsValue) {
        let address = Self::key(key);
        if let Some(record) = self.entries.get_mut(&address) {
            record.value = Some(value);
            return;
        }
        let mut record = Box::new(WeakRecord {
            key: address,
            table: self,
            value: Some(value),
            next: ptr::null_mut(),
            prev: ptr::null_mut(),
        });
        // SAFETY: `key` is alive for the call, so its record list is stable
        // even if the key is the object that owns this table.
        unsafe {
            let data = (*key.value_ptr()).get_ptr();
            WeakRefList::push_front(ptr::addr_of!((*data).weak_refs), &mut *record);
        }
        self.entries.insert(address, record);
    }

    /// Remove the entry for `key`; `true` when there was one.
    pub fn remove(&mut self, key: &ObjRef) -> bool {
        self.entries.remove(&Self::key(key)).is_some()
    }
}

impl Drop for WeakTable {
    fn drop(&mut self) {
        // One record at a time: releasing a value may run destructors that
        // remove further records from this table.
        let keys: Vec<usize> = self.entries.keys().copied().collect();
        for key in keys {
            let record = self.entries.remove(&key);
            drop(record);
        }
    }
}
