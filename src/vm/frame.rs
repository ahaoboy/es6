//! Activation record.
//!
//! QuickJS' equivalent is `JSStackFrame` (quickjs.c:427) with `var_refs`,
//! `cur_sp` and the operand stack of `JS_CallInternal` (quickjs.c:18051).
//! The frame is heap owned so `await` and generator `yield` can move it into
//! the job queue and back.

use std::rc::Rc;

use crate::bytecode::FunctionDef;
use crate::object::ObjRef;
use crate::value::{EnvRef, JsValue};

use super::{ArgumentStack, ValueStack};

/// Dispatch result for one opcode.
///
/// Payloads stay on the value stack (and `frame.pc` carries the resume
/// point), so the common `Continue` path returns a single-byte enum instead
/// of a 24-byte tagged value — the interpreter executes this return once per
/// opcode.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Continue,
    Return,
    Await,
    /// `yield`: suspend the frame at `frame.pc` (quickjs `OP_yield`,
    /// quickjs.c:20871).
    Yield,
}

pub(crate) enum RunOutcome {
    Return(JsValue),
    Suspended,
    /// The frame suspended at a `yield` and moved out with the value.
    Yield {
        frame: Box<Frame>,
        value: JsValue,
    },
}

/// Installed exception handler. `catch_pc` mirrors the recovery label of
/// `OP_try_start` in QuickJS (`quickjs.c:18051` exception path).
pub(crate) struct Handler {
    pub(crate) catch_pc: usize,
    pub(crate) stack_len: usize,
    pub(crate) env: Option<EnvRef>,
    pub(crate) local_frames: usize,
    pub(crate) locals: usize,
    pub(crate) index: usize,
}

/// Activation record. QuickJS' equivalent is `JSStackFrame` (quickjs.c:427)
/// with `var_refs`, `sp` and the operand stack in `JS_CallInternal`
/// (quickjs.c:18051). It is owned so `await` can move it into the job queue.
pub(crate) struct Frame {
    pub(crate) definition: Rc<FunctionDef>,
    pub(crate) env: Option<EnvRef>,
    /// Flat slot storage for non-capturing functions, mirroring
    /// `JSStackFrame.slots`. Each entry is `(offset, size)`.
    pub(crate) local_frames: Vec<(usize, usize)>,
    /// Base and size of the innermost local scope, cached so the dominant
    /// `depth == 0` access does not walk `local_frames` (QuickJS keeps the
    /// equivalent in `JSStackFrame.slots`).
    pub(crate) local_offset: usize,
    pub(crate) local_size: usize,
    pub(crate) locals: Vec<JsValue>,
    pub(crate) this: JsValue,
    /// A sloppy call with an undefined/null receiver: this resolves to the
    /// global object lazily, so callees that never read it skip the Rc
    /// traffic entirely.
    pub(crate) global_this: bool,
    pub(crate) callee: Option<JsValue>,
    pub(crate) stack: ValueStack,
    pub(crate) arguments: ArgumentStack,
    pub(crate) handlers: Vec<Handler>,
    pub(crate) pc: usize,
    pub(crate) completion: Option<ObjRef>,
}

impl Frame {
    pub(crate) fn new() -> Box<Self> {
        Box::new(Self {
            definition: FunctionDef::empty(),
            env: None,
            local_frames: Vec::new(),
            local_offset: 0,
            local_size: 0,
            locals: Vec::new(),
            this: JsValue::Undefined,
            global_this: false,
            callee: None,
            stack: ValueStack::with_capacity(32),
            arguments: ArgumentStack::new(),
            handlers: Vec::new(),
            pc: 0,
            completion: None,
        })
    }

    /// Reset the flat frame and the optional environment for a fresh call.
    /// Pooled frames arrive empty (`recycle_frame` clears them), so only the
    /// root scope has to be materialized.
    #[inline(always)]
    pub(crate) fn begin(&mut self, own_env: bool) {
        self.local_offset = 0;
        self.local_size = 0;
        let size = self.definition.env_size as usize;
        self.locals.resize(size, JsValue::Undefined);
        self.local_frames.push((0, size));
        self.local_size = size;
        // Leading plain parameters land directly in their slots, like
        // QuickJS' contiguous argument buffer (quickjs.c:18132). Captured
        // parameters are read from the environment, so both stores receive
        // the value; a write later updates only the captured one.
        let simple = (self.definition.simple_params as usize).min(size);
        for index in 0..simple {
            if let Some(value) = self.arguments.get(index) {
                self.locals[index] = value.clone();
            }
        }
        if self.definition.is_class_fields {
            for slot in 0..size {
                self.locals[slot] = crate::object::Object::from_value(&self.this)
                    .map(|object| object.get(&slot.to_string()))
                    .unwrap_or(JsValue::Undefined);
            }
        }
        if !own_env {
            return;
        }
        if let Some(env) = &self.env {
            let slots = env.len();
            for index in 0..simple.min(slots) {
                if let Some(value) = self.arguments.get(index) {
                    env.set_slot(index, value.clone());
                }
            }
        }
        if self.definition.is_class_fields
            && let Some(env) = &self.env
        {
            super::call::copy_this_fields(&self.this, env, self.definition.env_size as usize);
        }
    }

    /// Drop every reference the frame still holds, for pool reuse. Large
    /// operand/local vectors are shrunk so a deep call does not pin memory
    /// for the lifetime of the runtime.
    pub(crate) fn clear(&mut self) {
        self.stack.clear();
        if self.stack.capacity() > 64 {
            self.stack.shrink_to(32);
        }
        self.arguments = ArgumentStack::new();
        self.handlers.clear();
        if self.handlers.capacity() > 8 {
            self.handlers.shrink_to(4);
        }
        self.locals.clear();
        if self.locals.capacity() > 64 {
            self.locals.shrink_to(16);
        }
        self.local_frames.clear();
        if self.local_frames.capacity() > 8 {
            self.local_frames.shrink_to(4);
        }
        self.local_offset = 0;
        self.local_size = 0;
        self.env = None;
        // Release the last function's bytecode graph instead of pinning it
        // in the frame pool.
        self.definition = FunctionDef::empty();
        self.this = JsValue::Undefined;
        self.global_this = false;
        self.callee = None;
        self.completion = None;
    }

    /// Effective receiver: substitutes the global object for sloppy calls
    /// that were invoked without one.
    #[inline(always)]
    pub(crate) fn this_value(&self, realm: &crate::runtime::Realm) -> JsValue {
        if self.global_this {
            JsValue::Object(realm.global.clone())
        } else {
            self.this.clone()
        }
    }

    /// Truncate the scope stack back to a saved depth (exception unwind).
    pub(crate) fn restore_scope(&mut self, local_frames: usize, locals: usize) {
        self.local_frames.truncate(local_frames);
        self.locals.truncate(locals);
        match self.local_frames.last() {
            Some((offset, size)) => {
                self.local_offset = *offset;
                self.local_size = *size;
            }
            None => {
                self.local_offset = 0;
                self.local_size = 0;
            }
        }
    }

    /// Index into `locals` for a flat (non-captured) slot at `depth`.
    #[inline(always)]
    pub(crate) fn local_index(&self, depth: u16, slot: u16) -> Option<usize> {
        if slot & crate::bytecode::ENV_SLOT != 0 {
            return None;
        }
        let (offset, size) = if depth == 0 {
            (self.local_offset, self.local_size)
        } else {
            let count = self.local_frames.len();
            let depth = depth as usize;
            if depth >= count {
                return None;
            }
            self.local_frames[count - 1 - depth]
        };
        let slot = slot as usize;
        if slot < size {
            Some(offset + slot)
        } else {
            None
        }
    }

    #[inline(always)]
    pub(crate) fn get_var(&self, depth: u16, slot: u16) -> JsValue {
        if slot & crate::bytecode::ENV_SLOT != 0 {
            let slot = (slot & !crate::bytecode::ENV_SLOT) as usize;
            let value = self
                .env
                .as_ref()
                .map(|env| env.get(depth as usize, slot))
                .unwrap_or(JsValue::Undefined);

            return value;
        }
        if depth == 0 {
            let slot = slot as usize;
            if slot < self.local_size
                && let Some(value) = self.locals.get(self.local_offset + slot)
            {
                return value.clone();
            }

            return JsValue::Undefined;
        }
        let count = self.local_frames.len();
        let depth = depth as usize;
        if depth >= count {
            return JsValue::Undefined;
        }
        let (offset, size) = self.local_frames[count - 1 - depth];
        let slot = slot as usize;
        if slot >= size {
            return JsValue::Undefined;
        }
        self.locals
            .get(offset + slot)
            .cloned()
            .unwrap_or(JsValue::Undefined)
    }

    /// Borrow a local slot without cloning it. Returns `None` for captured
    /// variables (which live in an environment) and out-of-range slots.
    #[inline(always)]
    pub(crate) fn get_var_ref(&self, depth: u16, slot: u16) -> Option<&JsValue> {
        if slot & crate::bytecode::ENV_SLOT != 0 {
            return None;
        }
        let (offset, size) = if depth == 0 {
            (self.local_offset, self.local_size)
        } else {
            let count = self.local_frames.len();
            let depth = depth as usize;
            if depth >= count {
                return None;
            }
            self.local_frames[count - 1 - depth]
        };
        let slot = slot as usize;
        if slot < size {
            self.locals.get(offset + slot)
        } else {
            None
        }
    }

    #[inline(always)]
    pub(crate) fn set_var(&mut self, depth: u16, slot: u16, value: JsValue) {
        if slot & crate::bytecode::ENV_SLOT != 0 {
            let slot = (slot & !crate::bytecode::ENV_SLOT) as usize;

            if let Some(env) = &self.env {
                env.set(depth as usize, slot, value);
            }
            return;
        }
        if depth == 0 {
            let slot = slot as usize;

            if slot < self.local_size
                && let Some(target) = self.locals.get_mut(self.local_offset + slot)
            {
                *target = value;
            }
            return;
        }
        let count = self.local_frames.len();
        let depth = depth as usize;
        if depth < count {
            let (offset, size) = self.local_frames[count - 1 - depth];
            let slot = slot as usize;
            if slot < size
                && let Some(target) = self.locals.get_mut(offset + slot)
            {
                *target = value;
            }
        }
    }
}

impl crate::gc::Trace for Handler {
    crate::gc::custom_trace!(this, mark, tracer, {
        if let Some(env) = &this.env {
            mark(env, tracer);
        }
    });
}

impl crate::gc::Trace for Frame {
    crate::gc::custom_trace!(this, mark, tracer, {
        if let Some(env) = &this.env {
            mark(env, tracer);
        }
        for value in &this.locals {
            mark(value, tracer);
        }
        mark(&this.this, tracer);
        if let Some(callee) = &this.callee {
            mark(callee, tracer);
        }
        for value in &this.stack {
            mark(value, tracer);
        }
        for value in &this.arguments {
            mark(value, tracer);
        }
        for handler in &this.handlers {
            mark(handler, tracer);
        }
        if let Some(completion) = &this.completion {
            mark(completion, tracer);
        }
    });
}
