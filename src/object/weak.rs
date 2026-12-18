//! Weak references keyed by objects: the storage of `WeakMap` and `WeakSet`,
//! following QuickJS' weak reference records (`JSWeakRefRecord`,
//! quickjs.c:64142).
//!
//! A key owns nothing; it only carries a unique id that indexes a per-thread
//! registry of weak tables containing entries for that key. Tables hold
//! entries in an `Rc<RefCell<..>>` so the key's registry entry can address
//! them with a `Weak` handle without raw pointers. When the key dies its
//! registry entry is cleared, releasing the values; when the collector traces
//! a live key it traces the values stored for it, which gives the ephemeron
//! semantics of QuickJS' `mark_weak_map_value` (quickjs.c:7569).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use rustc_hash::FxHashMap;

use crate::gc::Tracer;
use crate::value::JsValue;

use super::ObjRef;

type WeakEntries = RefCell<FxHashMap<u32, JsValue>>;

thread_local! {
    static NEXT_KEY_ID: Cell<u32> = const { Cell::new(1) };
    /// For each live weak-collection key id, the tables that currently hold
    /// an entry for it. Dead tables are pruned lazily.
    static KEY_TABLES: RefCell<FxHashMap<u32, Vec<Weak<WeakEntries>>>> =
        RefCell::new(FxHashMap::default());
}

/// Head of a key's record list. Lives in the key object itself and does not
/// allocate for keys that are never used in a weak collection.
#[derive(Default)]
pub struct WeakRefList(Cell<u32>);

impl WeakRefList {
    /// Unique id of this object as a weak key, assigned on first use.
    pub(crate) fn key_id(&self) -> u32 {
        let id = self.0.get();
        if id != 0 {
            return id;
        }
        let id = NEXT_KEY_ID.with(|next| {
            let id = next.get();
            next.set(id + 1);
            id
        });
        self.0.set(id);
        id
    }

    /// Visit the values of every weak entry of this key.
    pub(crate) fn trace(&self, tracer: &mut Tracer) {
        let id = self.0.get();
        if id != 0 {
            trace_key(id, tracer);
        }
    }

    /// Remove every weak entry of this key from its tables, then release the
    /// values. The two passes keep a value destructor from touching the list
    /// that is being torn down.
    pub(crate) fn reset(&self) {
        let id = self.0.get();
        if id != 0 {
            clear_key(id);
        }
    }
}

fn trace_key(id: u32, tracer: &mut Tracer) {
    let tables: Vec<Weak<WeakEntries>> = KEY_TABLES.with(|registry| {
        registry
            .borrow()
            .get(&id)
            .map(|tables| tables.to_vec())
            .unwrap_or_default()
    });
    for table in tables {
        let Some(table) = table.upgrade() else {
            continue;
        };
        let table = table.borrow();
        if let Some(value) = table.get(&id) {
            trace_value(value, tracer);
        }
    }
}

fn clear_key(id: u32) {
    let tables = KEY_TABLES.with(|registry| {
        let mut registry = registry.borrow_mut();
        let tables = registry.remove(&id);
        if registry.is_empty() {
            registry.shrink_to_fit();
        }
        tables
    });
    let Some(tables) = tables else {
        return;
    };
    let mut removed = Vec::new();
    for table in tables {
        let Some(table) = table.upgrade() else {
            continue;
        };
        if let Some(value) = table.borrow_mut().remove(&id) {
            removed.push(value);
        }
    }
    drop(removed);
}

#[inline]
fn trace_value(value: &JsValue, tracer: &mut Tracer) {
    // SAFETY: `JsValue`'s Trace implementation visits its object handle.
    crate::gc::trace_child(value, tracer);
}

/// Entries keyed by object identity, with weak keys.
pub struct WeakTable {
    entries: Rc<WeakEntries>,
}

impl Default for WeakTable {
    fn default() -> Self {
        Self::new()
    }
}

impl WeakTable {
    pub fn new() -> Self {
        Self {
            entries: Rc::new(RefCell::new(FxHashMap::default())),
        }
    }

    fn key(key: &ObjRef) -> u32 {
        key.borrow().weak_refs.key_id()
    }

    /// Stable identity of an object used as a weak key. Callers that already
    /// hold a mutable borrow of the key must resolve the id before taking the
    /// borrow and use the `*_id` methods.
    pub fn object_id(key: &ObjRef) -> u32 {
        Self::key(key)
    }

    /// The value stored for `key`.
    #[inline]
    pub fn get(&self, key: &ObjRef) -> Option<JsValue> {
        self.get_id(Self::key(key))
    }

    pub fn get_id(&self, id: u32) -> Option<JsValue> {
        self.entries.borrow().get(&id).cloned()
    }

    #[inline]
    pub fn contains_key(&self, key: &ObjRef) -> bool {
        self.contains_key_id(Self::key(key))
    }

    pub fn contains_key_id(&self, id: u32) -> bool {
        self.entries.borrow().contains_key(&id)
    }

    /// Insert or replace the entry for `key`.
    pub fn insert(&mut self, key: &ObjRef, value: JsValue) {
        let id = Self::key(key);
        self.insert_id(id, value);
    }

    pub fn insert_id(&mut self, id: u32, value: JsValue) {
        if let Some(slot) = self.entries.borrow_mut().get_mut(&id) {
            *slot = value;
            return;
        }
        self.entries.borrow_mut().insert(id, value);
        let table = Rc::downgrade(&self.entries);
        KEY_TABLES.with(|registry| {
            let mut registry = registry.borrow_mut();
            let tables = registry.entry(id).or_default();
            // Drop stale weak handles left by dead tables while we are here.
            tables.retain(|existing| existing.strong_count() > 0);
            tables.push(table);
        });
    }

    /// Remove the entry for `key`; `true` when there was one.
    pub fn remove(&mut self, key: &ObjRef) -> bool {
        self.remove_id(Self::key(key))
    }

    pub fn remove_id(&mut self, id: u32) -> bool {
        self.entries.borrow_mut().remove(&id).is_some()
    }
}

impl Drop for WeakTable {
    fn drop(&mut self) {
        let ids: Vec<u32> = self.entries.borrow().keys().copied().collect();
        let identity = Rc::as_ptr(&self.entries);
        if ids.is_empty() {
            return;
        }
        KEY_TABLES.with(|registry| {
            let mut registry = registry.borrow_mut();
            for id in ids {
                if let Some(tables) = registry.get_mut(&id) {
                    tables.retain(|table| table.as_ptr() != identity);
                    if tables.is_empty() {
                        registry.remove(&id);
                    }
                }
            }
            if registry.is_empty() {
                registry.shrink_to_fit();
            }
        });
    }
}
