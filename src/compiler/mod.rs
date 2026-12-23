use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::ast::*;
use crate::bytecode::{BinaryKind, ClassDef, ClassMethod, CompareOp, Constant, FunctionDef, Op};
use crate::parser::ParseError;

#[derive(Clone)]
struct Binding {
    slot: u16,
    /// Boxed in the environment because a nested function references it
    /// (QuickJS `is_captured`, quickjs.c:35111).
    captured: bool,
}

#[derive(Clone)]
struct ScopeFrame {
    bindings: HashMap<String, Binding>,
    size: u16,
    /// Whether this lexical frame materializes an environment layer at
    /// runtime (PushEnv); flat scopes use PushScope and no environment.
    env_layer: bool,
    /// Names referenced from nested functions of the owning function; a
    /// declaration whose name is present is stored in the environment.
    captured_names: Rc<HashSet<String>>,
}

impl ScopeFrame {
    fn new(captured_names: Rc<HashSet<String>>) -> Self {
        Self {
            bindings: HashMap::new(),
            size: 0,
            env_layer: false,
            captured_names,
        }
    }

    /// Slot operand for a binding, tagged when it lives in the environment.
    fn slot_ref(&self, name: &str) -> u16 {
        match self.bindings.get(name) {
            Some(binding) if binding.captured => binding.slot | crate::bytecode::ENV_SLOT,
            Some(binding) => binding.slot,
            None => 0,
        }
    }

    fn declare(&mut self, name: &str) -> u16 {
        if let Some(binding) = self.bindings.get(name) {
            return binding.slot;
        }
        let slot = self.size;
        let captured = self.captured_names.contains(name);
        self.bindings
            .insert(name.to_owned(), Binding { slot, captured });
        self.size += 1;
        slot
    }
}

#[derive(Clone, Copy)]
struct VarRef {
    depth: u16,
    slot: u16,
}

struct BreakContext {
    label: Option<String>,
    env_depth: usize,
    stack_cleanup: usize,
    try_depth: usize,
    jumps: Vec<usize>,
}

struct LoopContext {
    label: Option<String>,
    env_depth: usize,
    stack_cleanup: usize,
    /// Operand values to drop when leaving this loop (its iterator, if any).
    exit_cleanup: usize,
    /// Index of the loop's own BreakContext, used to find nested loops.
    break_index: usize,
    try_depth: usize,
    continue_target: Option<usize>,
    continue_jumps: Vec<usize>,
}

#[derive(Clone, Copy)]
enum BindingMode {
    Auto,
    Global,
}

/// Name of the exports namespace parameter of a compiled module body.
///
/// It corresponds to the `exports` argument of a CommonJS-style module wrapper;
/// QuickJS instead keeps `JSModuleDef` bindings in the module record
/// (`JSModuleDef`, quickjs.c:4381), which is the same indirection without a
/// named parameter.
pub const MODULE_EXPORTS_BINDING: &str = "__module_exports__";

pub fn compile_program(program: &Program) -> Result<Rc<FunctionDef>, ParseError> {
    let mut compiler = Compiler::new(program, true, Vec::new(), "<eval>".into());
    compiler.compile_script(program.body)?;
    let strict = has_use_strict(program, program.body);
    let def = compiler.finish("<eval>", 0, false, false, false, strict);
    // Top-level bytecode is an acyclic compile-time tree; it stays `Rc` and
    // does not participate in tracing.
    Ok(Rc::new(def))
}

/// Compile an ES module body into a function taking the exports namespace.
///
/// ES modules are strict and their bindings are module-scoped, so the body is
/// compiled as a function rather than as global script code. This is the
/// equivalent of wrapping the source in `(function (exports) { ... })`, which
/// keeps top-level `var`/`let`/`const` private to the module — the role
/// `JSModuleDef` plays in QuickJS (quickjs.c:4381).
pub fn compile_module(program: &mut Program) -> Result<Rc<FunctionDef>, ParseError> {
    let name = program.add_static_string("<module>");
    let exports = program.add_static_string(MODULE_EXPORTS_BINDING);
    let param = program.push_pattern(Pattern::Ident(exports));
    let params = program.push_list(&[param]);
    let function = Function {
        name: Some(name),
        params,
        body: FunctionBody::Block(program.body),
        is_arrow: false,
        is_async: false,
        is_generator: false,
        span: Span::default(),
    };
    let mut compiler = Compiler::new(program, true, Vec::new(), "<module>".into());
    compiler.strict = true;
    let def = compiler.compile_function(function, false, false, false, None)?;
    Ok(def)
}

pub fn compile_function_source(
    program: &Program,
    function: FunctionId,
) -> Result<Rc<FunctionDef>, ParseError> {
    let function = program.function(function);
    let name = function
        .name
        .map(|name| program.str(name))
        .unwrap_or_default()
        .to_owned();
    let mut compiler = Compiler::new(program, false, Vec::new(), name);
    let def = compiler.compile_function(function, false, false, false, None)?;
    Ok(def)
}

/// Scope-resolving bytecode emitter. The two-level scope model corresponds to
/// QuickJS' `JSFunctionDef` + `JSVarDef`/`closure_var` bookkeeping and its
/// `emit_op` helpers (quickjs.c:24059).
struct Compiler<'a> {
    ast: &'a Program,
    /// Mirrors `FunctionDef::own_env`, known from the function's nested
    /// references before its body is compiled.
    own_env: bool,
    code: Vec<Op>,
    positions: Vec<u32>,
    span: Span,
    constants: Vec<Constant>,
    prop_caches: Vec<crate::object::PropCache>,
    local_frames: Vec<ScopeFrame>,
    captured_frames: Vec<ScopeFrame>,
    /// This function reads a captured parent binding: it must route its
    /// variable accesses through the environment chain.
    used_captured: bool,
    script: bool,
    strict: bool,
    breakables: Vec<BreakContext>,
    loops: Vec<LoopContext>,
    try_depth: usize,
    finally_stack: Vec<ListId>,
    temp_counter: usize,
    simple_params: u16,
    source_name: String,
    super_allowed: bool,
    /// This function must expose its closure's environment to nested
    /// functions even though it allocates no environment frame itself.
    needs_chain: bool,
    /// Label of a loop directly under a label: statement, consumed by the
    /// loop compiler so continue label resolves.
    pending_label: Option<String>,
    /// Top lexical frames whose bindings are temporarily out of scope for
    /// the compiler while still occupying a runtime frame slot.
    hidden_scopes: usize,
}

impl<'a> Compiler<'a> {
    fn new(
        ast: &'a Program,
        script: bool,
        captured_frames: Vec<ScopeFrame>,
        source_name: String,
    ) -> Self {
        Self {
            ast,
            own_env: false,
            code: Vec::new(),
            positions: Vec::new(),
            span: Span::default(),
            constants: Vec::new(),
            prop_caches: Vec::new(),
            local_frames: vec![ScopeFrame::new(Rc::new(HashSet::new()))],
            captured_frames,
            used_captured: false,
            script,
            strict: false,
            breakables: Vec::new(),
            loops: Vec::new(),
            try_depth: 0,
            finally_stack: Vec::new(),
            temp_counter: 0,
            simple_params: 0,
            source_name,
            super_allowed: false,
            needs_chain: false,
            pending_label: None,
            hidden_scopes: 0,
        }
    }

    fn finish(
        mut self,
        name: &str,
        length: u32,
        is_arrow: bool,
        is_async: bool,
        is_generator: bool,
        strict: bool,
    ) -> FunctionDef {
        if !matches!(self.code.last(), Some(Op::Return | Op::ReturnUndefined)) {
            self.emit(Op::ReturnUndefined);
        }
        // An environment frame is allocated only when this function can
        // capture bindings of its own; a function that merely reads an
        // enclosing function's captured bindings reuses that environment.
        // `own_env` was fixed before compiling the body so that captured
        // reference depths stay consistent with the runtime frame layout.
        let own_env = self.own_env;
        let use_env = self.used_captured || own_env || self.needs_chain;
        let uses_callee = self.code.iter().any(|op| {
            matches!(
                op,
                Op::Callee
                    | Op::SuperGetProp
                    | Op::CallSuperMethod(_)
                    | Op::CallSuperMethodSpread
                    | Op::SuperCall(_)
            )
        });

        FunctionDef {
            name: Rc::from(name),
            code: self.code,
            positions: self.positions,
            constants: self.constants,
            prop_caches: self
                .prop_caches
                .into_iter()
                .map(std::cell::RefCell::new)
                .collect(),
            env_size: self.local_frames[0].size,
            use_env,
            own_env,
            length,
            is_arrow,
            is_async,
            is_generator,
            strict,
            is_class_fields: name == "<class_fields>",
            simple_params: self.simple_params,
            source: self.source_name,
            name_atom: crate::string::JsString::from(name),
            uses_callee,
        }
    }

    fn error(&self, message: impl Into<String>) -> ParseError {
        ParseError {
            message: message.into(),
            line: 0,
            column: 0,
            offset: 0,
        }
    }

    fn text(&self, id: StrId) -> &'a str {
        self.ast.str(id)
    }

    fn stmt_kind(&self, id: StmtId) -> StmtKind {
        self.ast.stmt_kind(id)
    }

    fn stmt_span(&self, id: StmtId) -> Span {
        self.ast.stmt_span(id)
    }

    fn expr_kind(&self, id: ExprId) -> ExprKind {
        self.ast.expr_kind(id)
    }

    fn expr_span(&self, id: ExprId) -> Span {
        self.ast.expr_span(id)
    }

    fn list(&self, id: ListId) -> &'a [u32] {
        self.ast.list(id)
    }

    fn function(&self, id: FunctionId) -> Function {
        self.ast.function(id)
    }

    fn class(&self, id: ClassId) -> ClassDecl {
        self.ast.class(id)
    }

    fn pattern(&self, id: PatternId) -> Pattern {
        self.ast.pattern(id)
    }

    fn object_property(&self, id: u32) -> ObjectProperty {
        self.ast.object_property(id)
    }

    fn object_pattern_property(&self, id: u32) -> ObjectPatternProperty {
        self.ast.object_pattern_property(id)
    }

    fn class_element(&self, id: u32) -> ClassElement {
        self.ast.class_element(id)
    }

    fn var_declarator(&self, id: u32) -> VarDeclarator {
        self.ast.var_declarator(id)
    }

    fn import_specifier(&self, id: u32) -> ImportSpecifier {
        self.ast.import_specifier(id)
    }

    fn export_specifier(&self, id: u32) -> ExportSpecifier {
        self.ast.export_specifier(id)
    }

    fn switch_case(&self, id: u32) -> SwitchCase {
        self.ast.switch_case(id)
    }

    fn emit(&mut self, op: Op) {
        self.code.push(op);
        self.positions.push(self.span.start as u32);
    }

    fn position(&self) -> usize {
        self.code.len()
    }

    fn emit_jump(&mut self, op: Op) -> usize {
        let index = self.code.len();
        self.code.push(op);
        self.positions.push(self.span.start as u32);
        index
    }

    fn patch_jump(&mut self, index: usize, target: usize) {
        match &mut self.code[index] {
            Op::Jump(value)
            | Op::JumpIfFalse(value)
            | Op::JumpIfTrue(value)
            | Op::JumpIfNotUndefined(value)
            | Op::JumpIfNullish(value)
            | Op::JumpIfNullishKeep(value)
            | Op::TryStart(value)
            | Op::IterNext(value)
            | Op::Yield(value)
            | Op::CompareVarsJump { target: value, .. }
            | Op::CompareVarConstJump { target: value, .. }
            | Op::BitAndVarConstJump { target: value, .. } => *value = target as u32,
            _ => {}
        }
    }

    fn add_constant(&mut self, constant: Constant) -> u32 {
        let index = self.constants.len() as u32;
        self.constants.push(constant);
        index
    }

    fn push_string(&mut self, value: &str) {
        let index = self.string_constant(value);
        self.emit(Op::PushConst(index));
    }

    fn string_constant(&mut self, value: &str) -> u32 {
        self.add_constant(Constant::String(crate::string::JsString::from(value)))
    }

    fn number_constant(&mut self, value: f64) -> u32 {
        let constant =
            if value.fract() == 0.0 && value >= i32::MIN as f64 && value <= i32::MAX as f64 {
                Constant::Int(value as i32)
            } else {
                Constant::Number(value)
            };
        self.add_constant(constant)
    }

    fn add_prop_cache(&mut self) -> u32 {
        let index = self.prop_caches.len() as u32;
        self.prop_caches.push(crate::object::PropCache::default());
        index
    }

    fn emit_get_prop_const(&mut self, name: &str) {
        let key = self.string_constant(name);
        let cache = self.add_prop_cache();
        self.emit(Op::GetPropConst { key, cache });
    }

    fn emit_get_global(&mut self, name: &str) {
        let name = self.string_constant(name);
        let cache = self.add_prop_cache();
        self.emit(Op::GetGlobal { name, cache });
    }

    fn emit_set_prop_const(&mut self, name: &str, keep: bool) {
        let key = self.string_constant(name);
        let cache = self.add_prop_cache();
        self.emit(if keep {
            Op::SetPropConstKeep { key, cache }
        } else {
            Op::SetPropConst { key, cache }
        });
    }

    fn name_is_captured(&self, name: &str) -> bool {
        self.local_frames[0].captured_names.contains(name)
    }

    fn resolve(&mut self, name: &str) -> Option<VarRef> {
        let local_len = self.local_frames.len();
        let hidden_start = local_len.saturating_sub(self.hidden_scopes);
        for (index, frame) in self.local_frames.iter().enumerate().rev() {
            if index >= hidden_start {
                continue;
            }
            if let Some(binding) = frame.bindings.get(name) {
                let depth = if binding.captured {
                    self.local_frames[index + 1..]
                        .iter()
                        .filter(|frame| frame.env_layer)
                        .count()
                } else {
                    local_len - 1 - index
                };
                return Some(VarRef {
                    depth: depth as u16,
                    slot: if binding.captured {
                        binding.slot | crate::bytecode::ENV_SLOT
                    } else {
                        binding.slot
                    },
                });
            }
        }
        let active_env_layers = self
            .local_frames
            .iter()
            .filter(|frame| frame.env_layer)
            .count();
        for (index, frame) in self.captured_frames.iter().enumerate() {
            if let Some(binding) = frame.bindings.get(name) {
                self.used_captured = true;
                // Ancestor bindings are only reachable through the
                // environment chain. `captured_frames` contains only frames
                // that materialize runtime environment layers.
                return Some(VarRef {
                    depth: (active_env_layers + index) as u16,
                    slot: binding.slot | crate::bytecode::ENV_SLOT,
                });
            }
        }
        let _ = local_len;
        None
    }

    fn scope_frame(&self) -> ScopeFrame {
        ScopeFrame::new(self.local_frames[0].captured_names.clone())
    }

    fn capture_frames(&self) -> Vec<ScopeFrame> {
        let mut frames: Vec<ScopeFrame> = Vec::new();
        for frame in self.local_frames.iter().rev() {
            // Only scopes that materialize an environment layer are visible
            // in the runtime environment chain.
            if frame.env_layer {
                frames.push(frame.clone());
            }
        }
        frames.extend(self.captured_frames.iter().cloned());
        frames
    }

    fn lookup_global_mode(&self) -> bool {
        self.script && self.local_frames.len() == 1
    }

    fn compile_script(&mut self, statements: ListId) -> Result<(), ParseError> {
        let captured = crate::compiler::helpers::nested_references(self.ast, statements);
        let frame_names = crate::compiler::helpers::script_frame_names(self.ast, statements);
        self.own_env = captured.iter().any(|name| frame_names.contains(name));
        self.local_frames[0].env_layer = self.own_env;
        self.local_frames[0].captured_names = Rc::new(captured);
        for name in collect_lexical_bindings(self.ast, statements) {
            self.local_frames[0].declare(&name);
        }
        let list = self.list(statements);
        // ES module imports are evaluated before the body of the module.
        for statement in list {
            if let StmtKind::Import(import) = self.stmt_kind(*statement) {
                self.compile_import(import)?;
            }
        }
        // Global `var` bindings are hoisted and initialized to undefined before
        // any statement runs; function declarations overwrite them afterwards.
        for name in collect_var_names(self.ast, statements) {
            self.emit(Op::Undefined);
            let name = self.string_constant(&name);
            self.emit(Op::SetGlobal(name));
        }
        self.hoist_functions(statements, true)?;
        for (index, statement) in list.iter().enumerate() {
            if matches!(
                self.stmt_kind(*statement),
                StmtKind::Function(_) | StmtKind::Import(_)
            ) {
                continue;
            }
            if index + 1 == list.len()
                && let StmtKind::Expr(expression) = self.stmt_kind(*statement)
            {
                self.compile_expr(expression)?;
                self.emit(Op::Return);
                return Ok(());
            }
            self.compile_statement(*statement)?;
        }
        self.emit(Op::Undefined);
        self.emit(Op::Return);
        Ok(())
    }

    fn compile_function_body(&mut self, statements: ListId) -> Result<(), ParseError> {
        // Only reachable for module bodies: imports are evaluated before any
        // statement, exactly like `compile_script` hoists them.
        let list = self.list(statements);
        for statement in list {
            if let StmtKind::Import(import) = self.stmt_kind(*statement) {
                self.compile_import(import)?;
            }
        }
        self.hoist_functions(statements, false)?;
        for statement in list {
            if matches!(
                self.stmt_kind(*statement),
                StmtKind::Function(_) | StmtKind::Import(_)
            ) {
                continue;
            }
            self.compile_statement(*statement)?;
        }
        Ok(())
    }

    pub(super) fn compile_child_function(
        &mut self,
        function: FunctionId,
        is_constructor: bool,
        super_allowed: bool,
        is_declaration: bool,
    ) -> Result<Rc<FunctionDef>, ParseError> {
        self.compile_child_function_with_inferred(
            function,
            is_constructor,
            super_allowed,
            is_declaration,
            None,
        )
    }

    pub(super) fn compile_child_function_with_inferred(
        &mut self,
        function: FunctionId,
        is_constructor: bool,
        super_allowed: bool,
        is_declaration: bool,
        inferred_name: Option<&str>,
    ) -> Result<Rc<FunctionDef>, ParseError> {
        let function = self.function(function);
        let def = self.compile_function(
            function,
            is_constructor,
            super_allowed,
            is_declaration,
            inferred_name,
        )?;
        Ok(def)
    }

    fn compile_function(
        &mut self,
        function: Function,
        is_constructor: bool,
        super_allowed: bool,
        is_declaration: bool,
        inferred_name: Option<&str>,
    ) -> Result<Rc<FunctionDef>, ParseError> {
        let captured_frames = self.capture_frames();
        let mut child = Compiler::new(
            self.ast,
            false,
            captured_frames,
            self.source_name.clone(),
        );
        let captured = crate::compiler::helpers::nested_references_body(self.ast, function.body);
        let mut declared = crate::compiler::helpers::function_declared_names(
            self.ast,
            function.params,
            function.body,
        );
        if !is_declaration
            && !function.is_arrow
            && let Some(name) = function.name
            && !self.text(name).is_empty()
        {
            declared.insert(self.text(name).to_owned());
        }
        if !function.is_arrow && function_body_uses_arguments(self.ast, function.body) {
            declared.insert("arguments".to_owned());
        }
        child.own_env = captured.iter().any(|name| declared.contains(name));
        child.local_frames[0].env_layer = child.own_env;
        child.needs_chain = captured.iter().any(|name| {
            child
                .captured_frames
                .iter()
                .any(|frame| frame.bindings.contains_key(name))
        });
        child.local_frames[0].captured_names = Rc::new(captured);
        child.super_allowed = super_allowed;
        child.strict = self.strict
            || match function.body {
                FunctionBody::Block(statements) => has_use_strict(self.ast, statements),
                FunctionBody::Expr(_) => false,
            };
        for param in self.list(function.params) {
            let param = *param;
            for name in pattern_names(self.ast, param) {
                child.local_frames[0].declare(&name);
            }
        }
        let uses_arguments = !function.is_arrow
            && function_body_uses_arguments(self.ast, function.body);
        if uses_arguments {
            child.local_frames[0].declare("arguments");
            let slot = child.local_frames[0].slot_ref("arguments");
            child.emit(Op::Arguments);
            child.emit(Op::SetVar { depth: 0, slot });
        }
        // Named function expressions bind their own name in the function
        // scope so the body can self-reference it, like QuickJS' function
        // scope var for named expressions (`js_parse_function_decl2`,
        // quickjs.c:37379). Declarations already resolve the name from the
        // enclosing scope, so they skip the per-call binding.
        if !is_declaration
            && !function.is_arrow
            && let Some(name) = function.name
            && !self.text(name).is_empty()
        {
            let name = self.text(name);
            child.local_frames[0].declare(name);
            let slot = child.local_frames[0].slot_ref(name);
            child.emit(Op::Callee);
            child.emit(Op::SetVar { depth: 0, slot });
        }
        if let FunctionBody::Block(statements) = function.body {
            for name in collect_var_names(self.ast, statements) {
                child.local_frames[0].declare(&name);
            }
            for name in collect_direct_bindings(self.ast, statements) {
                child.local_frames[0].declare(&name);
            }
        }
        // Leading plain identifiers are pre-filled into slots 0..n by the
        // frame prologue (Frame::begin), removing one dispatch per
        // parameter; anything after the first non-simple parameter keeps the
        // bytecode path (defaults, patterns, rest).
        let mut simple_params = 0u16;
        for param in self.list(function.params) {
            if matches!(self.pattern(*param), Pattern::Ident(_)) {
                simple_params += 1;
            } else {
                break;
            }
        }
        child.simple_params = simple_params;
        for (index, param) in self.list(function.params).iter().enumerate() {
            let param = *param;
            if (index as u16) < simple_params {
                continue;
            }
            match self.pattern(param) {
                Pattern::Rest(inner) => {
                    child.emit(Op::RestArgs(index as u16));
                    child.bind_pattern(inner, BindingMode::Auto)?;
                }
                _ => {
                    child.emit(Op::LoadArg(index as u16));
                    child.bind_pattern(param, BindingMode::Auto)?;
                }
            }
        }
        match function.body {
            FunctionBody::Block(statements) => {
                child.compile_function_body(statements)?;
            }
            FunctionBody::Expr(expression) => {
                child.compile_expr(expression)?;
                child.emit(Op::Return);
            }
        }
        let name = function
            .name
            .map(|name| self.text(name))
            .or(inferred_name)
            .unwrap_or("<anonymous>");
        let mut length = 0u32;
        for param in self.list(function.params) {
            match self.pattern(*param) {
                Pattern::Ident(_) => length += 1,
                Pattern::Assign { target, .. }
                    if matches!(self.pattern(target), Pattern::Ident(_)) =>
                {
                    length += 1
                }
                _ => break,
            }
        }
        let is_arrow = function.is_arrow;
        let is_async = function.is_async;
        let is_generator = function.is_generator;
        let is_strict = child.strict;
        let _ = is_constructor;
        Ok(Rc::new(child.finish(
            name,
            length,
            is_arrow,
            is_async,
            is_generator,
            is_strict,
        )))
    }

    fn hoist_functions(
        &mut self,
        statements: ListId,
        _script_scope: bool,
    ) -> Result<(), ParseError> {
        let list = self.list(statements);
        for statement in list {
            let function = match self.stmt_kind(*statement) {
                StmtKind::Function(function) => Some(function),
                // `export function f() {}` hoists like a plain declaration.
                StmtKind::Export(export) => match export.kind {
                    ExportKind::Declaration(inner) => match self.stmt_kind(inner) {
                        StmtKind::Function(function) => Some(function),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            };
            let Some(function) = function else {
                continue;
            };
            let Some(name) = self.function(function).name else {
                continue;
            };
            let name = self.text(name);
            let def = self.compile_child_function(function, false, false, true)?;
            let constant = self.add_constant(Constant::Function(def));
            self.emit(Op::Closure(constant));
            self.store_ident(name, BindingMode::Auto);
        }
        Ok(())
    }
}

mod class;
mod expr;
mod helpers;
mod pattern;
mod stmt;

use helpers::*;
