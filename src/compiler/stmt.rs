//! Statement compilation: control flow, loops, try/catch and switch.
//!
//! Counterpart of js_parse_statement_or_decl (quickjs.c:29374) lowering.

use super::*;

enum LoopLimit {
    Var { depth: u16, slot: u16 },
    Const(f64),
}

struct ForNextPlan {
    depth: u16,
    slot: u16,
    delta: i8,
    limit: LoopLimit,
    op: CompareOp,
}

impl Compiler<'_> {
    /// Static imports are lowered to the host `require()` bridge:
    ///
    /// ```text
    /// GetGlobal require; PushConst "fs"; Call 1
    /// Dup; GetPropConst readFileSync; SetVar ...
    /// Pop
    /// ```
    pub(super) fn compile_import(&mut self, import: ImportDecl) -> Result<(), ParseError> {
        let source = self.text(import.source).to_owned();
        self.compile_require(&source);

        for specifier in self.list(import.specifiers) {
            match self.import_specifier(*specifier) {
                ImportSpecifier::Namespace(local) => {
                    let local = self.text(local);
                    self.emit(Op::Dup);
                    self.store_ident(local, BindingMode::Auto);
                }
                ImportSpecifier::Default(local) => {
                    let local = self.text(local);
                    self.emit(Op::Dup);
                    self.emit(Op::ImportDefault);
                    self.store_ident(local, BindingMode::Auto);
                }
                ImportSpecifier::Named { imported, local } => {
                    let imported = self.text(imported);
                    let local = self.text(local);
                    self.emit(Op::Dup);
                    if imported == "default" {
                        self.emit(Op::ImportDefault);
                    } else {
                        self.emit_get_prop_const(imported);
                    }
                    self.store_ident(local, BindingMode::Auto);
                }
            }
        }
        self.emit(Op::Pop);
        Ok(())
    }

    fn compile_require(&mut self, source: &str) {
        self.emit_get_global("require");
        let source = self.string_constant(source);
        self.emit(Op::PushConst(source));
        self.emit(Op::Call(1));
    }

    fn emit_module_exports(&mut self) {
        self.emit_ident_load(MODULE_EXPORTS_BINDING);
    }

    /// Pops `[exports, value]` and stores `value` under `name`.
    fn store_export(&mut self, name: &str) {
        self.emit_set_prop_const(name, false);
        self.emit(Op::Pop);
    }

    /// Record the exports of a module statement (`ModuleItem` evaluation,
    /// ES2022 16.2.1.6). The namespace is an ordinary object passed to the
    /// compiled module body, like the exports object of QuickJS' module
    /// bindings (`JSModuleDef`, quickjs.c:4381).
    pub(super) fn compile_export(&mut self, export: ExportDecl) -> Result<(), ParseError> {
        match export.kind {
            ExportKind::Default(expression) => {
                self.emit_module_exports();
                self.compile_expr(expression)?;
                self.store_export("default");
            }
            ExportKind::Declaration(statement) => {
                self.compile_statement(statement)?;
                for name in declaration_names(self.ast, statement) {
                    self.emit_module_exports();
                    self.emit_ident_load(&name);
                    self.store_export(&name);
                }
            }
            ExportKind::Named(specifiers) => {
                for specifier in self.list(specifiers) {
                    let specifier = self.export_specifier(*specifier);
                    let local = self.text(specifier.local).to_owned();
                    let exported = self.text(specifier.exported).to_owned();
                    self.emit_module_exports();
                    if let Some(source) = export.source {
                        let source = self.text(source);
                        self.compile_require(source);
                        self.emit_get_prop_const(&local);
                    } else {
                        self.emit_ident_load(&local);
                    }
                    self.store_export(&exported);
                }
            }
            ExportKind::All { alias } => {
                let Some(source) = export.source else {
                    return Err(self.error("`export *` requires a module specifier"));
                };
                let source = self.text(source);
                if let Some(alias) = alias {
                    let alias = self.text(alias);
                    self.emit_module_exports();
                    self.compile_require(source);
                    self.store_export(alias);
                } else {
                    self.emit_module_exports();
                    self.compile_require(source);
                    self.emit(Op::ExportAll);
                }
            }
        }
        Ok(())
    }

    pub(super) fn compile_statement(&mut self, statement: StmtId) -> Result<(), ParseError> {
        self.span = self.stmt_span(statement);
        match self.stmt_kind(statement) {
            StmtKind::Empty | StmtKind::Debugger => {}
            StmtKind::Expr(expression) => {
                if !self.compile_discard_expr(expression)? {
                    self.compile_expr(expression)?;
                    self.emit(Op::Pop);
                }
            }
            StmtKind::Block(statements) => {
                self.compile_block(statements)?;
            }
            StmtKind::Var(declaration) => {
                self.compile_var_declaration(declaration)?;
            }
            StmtKind::Function(function) => {
                let name = self.function(function).name;
                let def = self.compile_child_function(function, false, false, true)?;
                let constant = self.add_constant(Constant::Function(def));
                self.emit(Op::Closure(constant));
                if let Some(name) = name {
                    let name = self.text(name);
                    self.store_ident(name, BindingMode::Auto);
                } else {
                    self.emit(Op::Pop);
                }
            }
            StmtKind::Class(class) => {
                let name = self.class(class).name;
                self.compile_class(class)?;
                if let Some(name) = name {
                    let name = self.text(name);
                    self.store_ident(name, BindingMode::Auto);
                } else {
                    self.emit(Op::Pop);
                }
            }
            StmtKind::Import(import) => self.compile_import(import)?,
            StmtKind::Export(export) => self.compile_export(export)?,
            StmtKind::If {
                test,
                consequent,
                alternate,
            } => {
                let else_jump = self.emit_test_jump(test, false)?;
                self.compile_stmt_or_block(consequent)?;
                if let Some(alternate) = alternate {
                    let end_jump = self.emit_jump(Op::Jump(0));
                    let else_target = self.position();
                    self.patch_jump(else_jump, else_target);
                    self.compile_stmt_or_block(alternate)?;
                    let end = self.position();
                    self.patch_jump(end_jump, end);
                } else {
                    let end = self.position();
                    self.patch_jump(else_jump, end);
                }
            }
            StmtKind::While { test, body } => {
                self.compile_while(test, body)?;
            }
            StmtKind::DoWhile { body, test } => {
                self.compile_do_while(body, test)?;
            }
            StmtKind::For {
                init,
                test,
                update,
                body,
            } => {
                self.compile_for(init, test, update, body)?;
            }
            StmtKind::ForIn { left, right, body } => {
                self.compile_for_in_of(left, right, body, true, false)?;
            }
            StmtKind::ForOf { left, right, body } => {
                self.compile_for_in_of(left, right, body, false, false)?;
            }
            StmtKind::Return(argument) => {
                if let Some(argument) = argument {
                    self.compile_expr(argument)?;
                    self.emit_active_finalizers()?;
                    self.emit(Op::Return);
                } else {
                    self.emit_active_finalizers()?;
                    self.emit(Op::ReturnUndefined);
                }
            }
            StmtKind::Break(label) => {
                let label = label.map(|label| self.text(label));
                self.compile_break(label)?;
            }
            StmtKind::Continue(label) => {
                let label = label.map(|label| self.text(label));
                self.compile_continue(label)?;
            }
            StmtKind::Throw(expression) => {
                self.compile_expr(expression)?;
                self.emit(Op::Throw);
            }
            StmtKind::Try {
                block,
                handler,
                finalizer,
            } => {
                self.compile_try(block, handler, finalizer)?;
            }
            StmtKind::Switch {
                discriminant,
                cases,
            } => {
                self.compile_switch(discriminant, cases)?;
            }
            StmtKind::Labeled { label, body } => {
                let label = self.text(label).to_owned();
                let is_loop = matches!(
                    self.stmt_kind(body),
                    StmtKind::While { .. }
                        | StmtKind::DoWhile { .. }
                        | StmtKind::For { .. }
                        | StmtKind::ForIn { .. }
                        | StmtKind::ForOf { .. }
                );
                if is_loop {
                    self.pending_label = Some(label.clone());
                }
                let context = BreakContext {
                    label: Some(label),
                    env_depth: self.local_frames.len(),
                    stack_cleanup: 0,
                    try_depth: self.try_depth,
                    jumps: Vec::new(),
                };
                self.breakables.push(context);
                let result = self.compile_statement(body);
                self.pending_label = None;
                result?;
                let context = self.breakables.pop().unwrap();
                let end = self.position();
                for jump in context.jumps {
                    self.patch_jump(jump, end);
                }
            }
        }
        Ok(())
    }

    pub(super) fn compile_stmt_or_block(&mut self, statement: StmtId) -> Result<(), ParseError> {
        self.compile_statement(statement)
    }

    pub(super) fn compile_block_statements(
        &mut self,
        statements: ListId,
    ) -> Result<(), ParseError> {
        self.hoist_functions(statements, false)?;
        for statement in self.list(statements) {
            if matches!(self.stmt_kind(*statement), StmtKind::Function(_)) {
                continue;
            }
            self.compile_statement(*statement)?;
        }
        Ok(())
    }

    pub(super) fn compile_block(&mut self, statements: ListId) -> Result<(), ParseError> {
        let names = collect_direct_bindings(self.ast, statements);
        if names.is_empty() {
            return self.compile_block_statements(statements);
        }
        let mut frame = self.scope_frame();
        for name in &names {
            frame.declare(name);
        }
        let size = frame.size;
        let has_captured = names
            .iter()
            .any(|name| frame.captured_names.contains(name));
        frame.env_layer = has_captured;
        self.local_frames.push(frame);
        if has_captured {
            self.emit(Op::PushEnv(size));
        } else {
            self.emit(Op::PushScope(size));
        }
        self.compile_block_statements(statements)?;
        if has_captured {
            self.emit(Op::PopEnv);
        } else {
            self.emit(Op::PopScope);
        }
        self.local_frames.pop();
        Ok(())
    }

    pub(super) fn compile_var_declaration(
        &mut self,
        declaration: VarDecl,
    ) -> Result<(), ParseError> {
        for declarator in self.list(declaration.declarations) {
            let declarator = self.var_declarator(*declarator);
            // `var x;` is fully handled by hoisting. In particular it must not
            // overwrite a parameter binding with the same name.
            if declarator.init.is_none() && declaration.kind == VarKind::Var {
                continue;
            }
            if let Some(init) = declarator.init {
                let inferred = match self.pattern(declarator.pattern) {
                    Pattern::Ident(name) => Some(self.text(name).to_string()),
                    _ => None,
                };
                self.compile_expr_with_inferred_name(init, inferred.as_deref())?;
            } else {
                self.emit(Op::Undefined);
            }
            if declaration.kind == VarKind::Var && self.lookup_global_mode() {
                self.bind_pattern(declarator.pattern, BindingMode::Global)?;
            } else {
                self.bind_pattern(declarator.pattern, BindingMode::Auto)?;
            }
        }
        Ok(())
    }

    /// Emit a condition branch, fusing `local < local` and `local < constant`
    /// with the jump when the test is a comparison (QuickJS keeps them as
    /// separate opcodes, but its interpreter threads them without a stack
    /// round-trip; the fused form gets the same effect here).
    pub(super) fn emit_test_jump(
        &mut self,
        test: ExprId,
        jump_if_true: bool,
    ) -> Result<usize, ParseError> {
        self.span = self.expr_span(test);
        let kind = self.expr_kind(test);
        if let ExprKind::Binary {
            op: BinaryOp::BitAnd,
            left,
            right,
        } = kind
            && let ExprKind::Ident(name) = self.expr_kind(left)
            && let ExprKind::Literal(Literal::Number(value)) = self.expr_kind(right)
            && value.fract() == 0.0
            && value >= i32::MIN as f64
            && value <= i32::MAX as f64
            && let Some(reference) = self.resolve(self.text(name))
        {
            return Ok(self.emit_jump(Op::BitAndVarConstJump {
                depth: reference.depth,
                slot: reference.slot,
                value: value as i32,
                jump_if_true,
                target: 0,
            }));
        }
        if let ExprKind::Binary { op, left, right } = kind
            && let Some(op) = comparison_op(op)
            && let ExprKind::Ident(name) = self.expr_kind(left)
            && let Some(left_ref) = self.resolve(self.text(name))
        {
            let right_kind = self.expr_kind(right);
            if let ExprKind::Ident(right_name) = right_kind
                && let Some(right_ref) = self.resolve(self.text(right_name))
            {
                return Ok(self.emit_jump(Op::CompareVarsJump {
                    op,
                    left_depth: left_ref.depth,
                    left_slot: left_ref.slot,
                    right_depth: right_ref.depth,
                    right_slot: right_ref.slot,
                    jump_if_true,
                    target: 0,
                }));
            }
            if let ExprKind::Literal(Literal::Number(value)) = right_kind
                && value.fract() == 0.0
                && value >= i32::MIN as f64
                && value <= i32::MAX as f64
            {
                return Ok(self.emit_jump(Op::CompareVarConstJump {
                    op,
                    depth: left_ref.depth,
                    slot: left_ref.slot,
                    value: value as i32,
                    jump_if_true,
                    target: 0,
                }));
            }
        }
        self.compile_expr(test)?;
        Ok(self.emit_jump(if jump_if_true {
            Op::JumpIfTrue(0)
        } else {
            Op::JumpIfFalse(0)
        }))
    }

    pub(super) fn compile_while(&mut self, test: ExprId, body: StmtId) -> Result<(), ParseError> {
        let start = self.position();
        let end_jump = self.emit_test_jump(test, false)?;
        let label = self.pending_label.take();
        let break_context = BreakContext {
            label: label.clone(),
            env_depth: self.local_frames.len(),
            stack_cleanup: 0,
            try_depth: self.try_depth,
            jumps: Vec::new(),
        };
        let loop_context = LoopContext {
            label,
            exit_cleanup: 0,
            break_index: self.breakables.len(),
            env_depth: self.local_frames.len(),
            stack_cleanup: 0,
            try_depth: self.try_depth,
            continue_target: Some(start),
            continue_jumps: Vec::new(),
        };
        self.breakables.push(break_context);
        self.loops.push(loop_context);
        self.compile_statement(body)?;
        let loop_context = self.loops.pop().unwrap();
        let break_context = self.breakables.pop().unwrap();
        self.emit(Op::Jump(start as u32));
        let end = self.position();
        self.patch_jump(end_jump, end);
        for jump in break_context.jumps {
            self.patch_jump(jump, end);
        }
        for jump in loop_context.continue_jumps {
            self.patch_jump(jump, start);
        }
        Ok(())
    }

    pub(super) fn compile_do_while(&mut self, body: StmtId, test: ExprId) -> Result<(), ParseError> {
        let start = self.position();
        let label = self.pending_label.take();
        let break_context = BreakContext {
            label: label.clone(),
            env_depth: self.local_frames.len(),
            stack_cleanup: 0,
            try_depth: self.try_depth,
            jumps: Vec::new(),
        };
        let loop_context = LoopContext {
            label,
            exit_cleanup: 0,
            break_index: self.breakables.len(),
            env_depth: self.local_frames.len(),
            stack_cleanup: 0,
            try_depth: self.try_depth,
            continue_target: None,
            continue_jumps: Vec::new(),
        };
        self.breakables.push(break_context);
        self.loops.push(loop_context);
        self.compile_statement(body)?;
        let continue_target = self.position();
        let test_jump = self.emit_test_jump(test, true)?;
        self.patch_jump(test_jump, start);
        let loop_context = self.loops.pop().unwrap();
        let break_context = self.breakables.pop().unwrap();
        let end = self.position();
        for jump in break_context.jumps {
            self.patch_jump(jump, end);
        }
        for jump in loop_context.continue_jumps {
            self.patch_jump(jump, continue_target);
        }
        Ok(())
    }

    /// Recognize `for (…; i < limit; i++)` so the increment and the loop
    /// test become one opcode. QuickJS keeps `OP_inc_loc` and the comparison
    /// separate; fusing them removes one dispatch and one local read.
    fn for_next_plan(
        &mut self,
        test: Option<ExprId>,
        update: Option<ExprId>,
    ) -> Option<ForNextPlan> {
        let test = test?;
        let update = update?;
        let ExprKind::Update {
            op: update_op,
            argument,
            ..
        } = self.expr_kind(update)
        else {
            return None;
        };
        let ExprKind::Ident(update_name) = self.expr_kind(argument) else {
            return None;
        };
        let update_name = self.text(update_name);
        let ExprKind::Binary { op, left, right } = self.expr_kind(test) else {
            return None;
        };
        let op = comparison_op(op)?;
        let ExprKind::Ident(test_name) = self.expr_kind(left) else {
            return None;
        };
        if self.text(test_name) != update_name {
            return None;
        }
        let reference = self.resolve(update_name)?;
        let limit = match self.expr_kind(right) {
            ExprKind::Ident(name) => {
                let name = self.text(name);
                let reference = self.resolve(name)?;
                LoopLimit::Var {
                    depth: reference.depth,
                    slot: reference.slot,
                }
            }
            ExprKind::Literal(Literal::Number(value))
                if value.fract() == 0.0
                    && value >= i32::MIN as f64
                    && value <= i32::MAX as f64 =>
            {
                LoopLimit::Const(value)
            }
            _ => return None,
        };
        Some(ForNextPlan {
            depth: reference.depth,
            slot: reference.slot,
            delta: if matches!(update_op, UpdateOp::Increment) {
                1
            } else {
                -1
            },
            limit,
            op,
        })
    }

    pub(super) fn compile_for(
        &mut self,
        init: Option<ForInit>,
        test: Option<ExprId>,
        update: Option<ExprId>,
        body: StmtId,
    ) -> Result<(), ParseError> {
        let lexical = matches!(
            init,
            Some(ForInit::Var(declaration)) if declaration.kind != VarKind::Var
        );
        if lexical {
            let Some(ForInit::Var(declaration)) = init else {
                unreachable!();
            };
            let names: Vec<String> = self
                .list(declaration.declarations)
                .iter()
                .flat_map(|declarator| {
                    pattern_names(self.ast, self.var_declarator(*declarator).pattern)
                })
                .collect();
            let captured = names.iter().any(|name| self.name_is_captured(name));
            if !captured {
                // No closure can observe the loop variables: keep them in a
                // flat lexical scope instead of materializing a fresh
                // environment per iteration.
                let outer_depth = self.local_frames.len();
                let mut frame = self.scope_frame();
                for name in &names {
                    frame.declare(name);
                }
                let size = frame.size;
                self.local_frames.push(frame);
                self.emit(Op::PushScope(size));
                self.compile_var_declaration(declaration)?;
                // An uncaptured block body scope can be hoisted around the
                // whole loop: its slots are rewritten on every iteration and
                // cannot be observed across iterations, so two scope opcodes
                // disappear from the hot loop.
                let hoisted_body = match self.stmt_kind(body) {
                    StmtKind::Block(statements) => {
                        let block_names = collect_direct_bindings(self.ast, statements);
                        if block_names.is_empty() {
                            None
                        } else {
                            let mut block_frame = self.scope_frame();
                            for name in &block_names {
                                block_frame.declare(name);
                            }
                            let captured = block_names
                                .iter()
                                .any(|name| block_frame.captured_names.contains(name));
                            if captured {
                                None
                            } else {
                                let body_size = block_frame.size;
                                self.local_frames.push(block_frame);
                                self.emit(Op::PushScope(body_size));
                                Some(statements)
                            }
                        }
                    }
                    _ => None,
                };
                let hidden = usize::from(hoisted_body.is_some());
                self.hidden_scopes += hidden;
                let start = self.position();
                let end_jump = if let Some(test) = test {
                    Some(self.emit_test_jump(test, false)?)
                } else {
                    None
                };
                let body_start = self.position();
                let next_plan = self.for_next_plan(test, update);
                self.hidden_scopes -= hidden;
                let label = self.pending_label.take();
                let break_context = BreakContext {
                    label: label.clone(),
                    env_depth: outer_depth,
                    stack_cleanup: 0,
                    try_depth: self.try_depth,
                    jumps: Vec::new(),
                };
                let loop_context = LoopContext {
                    label,
                    exit_cleanup: 0,
                    break_index: self.breakables.len(),
                    env_depth: self.local_frames.len(),
                    stack_cleanup: 0,
                    try_depth: self.try_depth,
                    continue_target: None,
                    continue_jumps: Vec::new(),
                };
                self.breakables.push(break_context);
                self.loops.push(loop_context);
                if let Some(statements) = hoisted_body {
                    self.compile_block_statements(statements)?;
                } else {
                    self.compile_statement(body)?;
                }
                let continue_target = self.position();
                self.hidden_scopes += hidden;
                let mut jumped = false;
                if let Some(plan) = next_plan {
                    match plan.limit {
                        LoopLimit::Var { depth, slot } => self.emit(Op::ForNext {
                            depth: plan.depth,
                            slot: plan.slot,
                            delta: plan.delta,
                            limit_depth: depth,
                            limit_slot: slot,
                            op: plan.op,
                            body: body_start as u32,
                        }),
                        LoopLimit::Const(value) => self.emit(Op::ForNextConst {
                            depth: plan.depth,
                            slot: plan.slot,
                            delta: plan.delta,
                            value: value as i32,
                            op: plan.op,
                            body: body_start as u32,
                        }),
                    }
                    jumped = true;
                }
                if !jumped
                    && let Some(update) = update
                    && let ExprKind::Update { op, argument, .. } = self.expr_kind(update)
                    && let ExprKind::Ident(name) = self.expr_kind(argument)
                    && let Some(reference) = self.resolve(self.text(name))
                {
                    self.emit(Op::UpdateVarJump {
                        depth: reference.depth,
                        slot: reference.slot,
                        delta: if matches!(op, UpdateOp::Increment) {
                            1
                        } else {
                            -1
                        },
                        target: start as u32,
                    });
                    jumped = true;
                }
                if !jumped {
                    if let Some(update) = update {
                        self.compile_expr(update)?;
                        self.emit(Op::Pop);
                    }
                    self.emit(Op::Jump(start as u32));
                }
                self.hidden_scopes -= hidden;
                let loop_context = self.loops.pop().unwrap();
                let break_context = self.breakables.pop().unwrap();
                let pop_pc = self.position();
                if hoisted_body.is_some() {
                    self.local_frames.pop();
                    self.emit(Op::PopScope);
                }
                self.emit(Op::PopScope);
                let end = self.position();
                if let Some(jump) = end_jump {
                    self.patch_jump(jump, pop_pc);
                }
                for jump in break_context.jumps {
                    self.patch_jump(jump, end);
                }
                for jump in loop_context.continue_jumps {
                    self.patch_jump(jump, continue_target);
                }
                self.local_frames.pop();
                return Ok(());
            }

            // Captured loop bindings materialize a fresh binding per
            // iteration (QuickJS `resolve_variables`, quickjs.c:35111).
            let mut frame = self.scope_frame();
            frame.env_layer = true;
            for declarator in self.list(declaration.declarations) {
                for name in pattern_names(self.ast, self.var_declarator(*declarator).pattern) {
                    frame.declare(&name);
                }
            }
            let size = frame.size;
            let bindings = frame.bindings.clone();
            self.local_frames.push(frame);
            self.emit(Op::PushEnv(size));
            self.compile_var_declaration(declaration)?;
            let loop_depth = self.local_frames.len();

            let mut iteration = self.scope_frame();
            iteration.env_layer = true;
            iteration.bindings = bindings.clone();
            iteration.size = size;
            self.local_frames.push(iteration);
            self.emit(Op::PushEnv(size));
            for binding in bindings.values() {
                let slot = if binding.captured {
                    binding.slot | crate::bytecode::ENV_SLOT
                } else {
                    binding.slot
                };
                self.emit(Op::GetVar { depth: 1, slot });
                self.emit(Op::SetVar { depth: 0, slot });
            }
            let start = self.position();
            let end_jump = if let Some(test) = test {
                Some(self.emit_test_jump(test, false)?)
            } else {
                None
            };
            let label = self.pending_label.take();
            let break_context = BreakContext {
                label: label.clone(),
                env_depth: loop_depth,
                stack_cleanup: 0,
                try_depth: self.try_depth,
                jumps: Vec::new(),
            };
            let loop_context = LoopContext {
                label,
                exit_cleanup: 0,
                break_index: self.breakables.len(),
                env_depth: self.local_frames.len(),
                stack_cleanup: 0,
                try_depth: self.try_depth,
                continue_target: None,
                continue_jumps: Vec::new(),
            };
            self.breakables.push(break_context);
            self.loops.push(loop_context);
            self.compile_statement(body)?;
            let continue_target = self.position();
            // Copy this iteration's bindings back to the loop frame, then
            // materialize the next iteration's environment before running the
            // update expression (ES2022 14.7.4.8: `CreatePerIteration-
            // Environment` precedes the increment, so closures from the
            // current iteration keep observing its values).
            for binding in bindings.values() {
                let slot = if binding.captured {
                    binding.slot | crate::bytecode::ENV_SLOT
                } else {
                    binding.slot
                };
                self.emit(Op::GetVar { depth: 0, slot });
                self.emit(Op::SetVar { depth: 1, slot });
            }
            self.emit(Op::PopEnv);
            self.local_frames.pop();
            self.emit(Op::PushEnv(size));
            let mut next = self.scope_frame();
            next.env_layer = true;
            next.bindings = bindings.clone();
            next.size = size;
            self.local_frames.push(next);
            for binding in bindings.values() {
                let slot = if binding.captured {
                    binding.slot | crate::bytecode::ENV_SLOT
                } else {
                    binding.slot
                };
                self.emit(Op::GetVar { depth: 1, slot });
                self.emit(Op::SetVar { depth: 0, slot });
            }
            if let Some(update) = update {
                self.compile_expr(update)?;
                self.emit(Op::Pop);
            }
            self.emit(Op::Jump(start as u32));
            let loop_context = self.loops.pop().unwrap();
            let break_context = self.breakables.pop().unwrap();
            let exit = self.position();
            if let Some(jump) = end_jump {
                self.patch_jump(jump, exit);
            }
            self.emit(Op::PopEnv);
            let end = self.position();
            for jump in break_context.jumps {
                self.patch_jump(jump, end);
            }
            for jump in loop_context.continue_jumps {
                self.patch_jump(jump, continue_target);
            }
            self.emit(Op::PopEnv);
            // Two runtime frames were popped above (iteration and loop
            // frame); mirror both in the compile-time scope stack.
            self.local_frames.pop();
            self.local_frames.pop();
            return Ok(());
        }
        match init {
            Some(ForInit::Var(declaration)) => self.compile_var_declaration(declaration)?,
            Some(ForInit::Expr(expression)) => {
                self.compile_expr(expression)?;
                self.emit(Op::Pop);
            }
            None => {}
        }
        let start = self.position();
        let end_jump = if let Some(test) = test {
            Some(self.emit_test_jump(test, false)?)
        } else {
            None
        };
        let body_start = self.position();
        let next_plan = self.for_next_plan(test, update);
        let label = self.pending_label.take();
        let break_context = BreakContext {
            label: label.clone(),
            env_depth: self.local_frames.len(),
            stack_cleanup: 0,
            try_depth: self.try_depth,
            jumps: Vec::new(),
        };
        let loop_context = LoopContext {
            label,
            exit_cleanup: 0,
            break_index: self.breakables.len(),
            env_depth: self.local_frames.len(),
            stack_cleanup: 0,
            try_depth: self.try_depth,
            continue_target: None,
            continue_jumps: Vec::new(),
        };
        self.breakables.push(break_context);
        self.loops.push(loop_context);
        self.compile_statement(body)?;
        let continue_target = self.position();
        let mut jumped = false;
        if let Some(plan) = next_plan {
            match plan.limit {
                LoopLimit::Var { depth, slot } => self.emit(Op::ForNext {
                    depth: plan.depth,
                    slot: plan.slot,
                    delta: plan.delta,
                    limit_depth: depth,
                    limit_slot: slot,
                    op: plan.op,
                    body: body_start as u32,
                }),
                LoopLimit::Const(value) => self.emit(Op::ForNextConst {
                    depth: plan.depth,
                    slot: plan.slot,
                    delta: plan.delta,
                    value: value as i32,
                    op: plan.op,
                    body: body_start as u32,
                }),
            }
            jumped = true;
        }
        if !jumped
            && let Some(update) = update
            && let ExprKind::Update { op, argument, .. } = self.expr_kind(update)
            && let ExprKind::Ident(name) = self.expr_kind(argument)
            && let Some(reference) = self.resolve(self.text(name))
        {
            self.emit(Op::UpdateVarJump {
                depth: reference.depth,
                slot: reference.slot,
                delta: if matches!(op, UpdateOp::Increment) {
                    1
                } else {
                    -1
                },
                target: start as u32,
            });
            jumped = true;
        }
        if !jumped {
            if let Some(update) = update {
                self.compile_expr(update)?;
                self.emit(Op::Pop);
            }
            self.emit(Op::Jump(start as u32));
        }
        let loop_context = self.loops.pop().unwrap();
        let break_context = self.breakables.pop().unwrap();
        let end = self.position();
        if let Some(jump) = end_jump {
            self.patch_jump(jump, end);
        }
        for jump in break_context.jumps {
            self.patch_jump(jump, end);
        }
        for jump in loop_context.continue_jumps {
            self.patch_jump(jump, continue_target);
        }
        Ok(())
    }

    pub(super) fn compile_for_in_of(
        &mut self,
        left: ForInit,
        right: ExprId,
        body: StmtId,
        is_in: bool,
        _is_await: bool,
    ) -> Result<(), ParseError> {
        let lexical = matches!(left, ForInit::Var(declaration) if declaration.kind != VarKind::Var);
        let captured = if lexical {
            let ForInit::Var(declaration) = left else {
                unreachable!();
            };
            self.list(declaration.declarations)
                .first()
                .map(|declarator| {
                    pattern_names(self.ast, self.var_declarator(*declarator).pattern)
                })
                .unwrap_or_default()
                .iter()
                .any(|name| self.name_is_captured(name))
        } else {
            false
        };
        let outer_depth = self.local_frames.len();
        self.compile_expr(right)?;
        self.emit(if is_in { Op::ForInInit } else { Op::IterInit });
        let mut flat_scope = false;
        if lexical && !captured {
            let ForInit::Var(declaration) = left else {
                unreachable!();
            };
            let mut frame = self.scope_frame();
            if let Some(declarator) = self.list(declaration.declarations).first() {
                for name in pattern_names(self.ast, self.var_declarator(*declarator).pattern) {
                    frame.declare(&name);
                }
            }
            let size = frame.size;
            self.local_frames.push(frame);
            self.emit(Op::PushScope(size));
            flat_scope = true;
        }
        let start = self.position();
        let end_jump = self.emit_jump(Op::IterNext(0));
        if lexical && captured {
            let ForInit::Var(declaration) = left else {
                unreachable!();
            };
            let mut frame = self.scope_frame();
            frame.env_layer = true;
            if let Some(declarator) = self.list(declaration.declarations).first() {
                for name in pattern_names(self.ast, self.var_declarator(*declarator).pattern) {
                    frame.declare(&name);
                }
            }
            let size = frame.size;
            self.local_frames.push(frame);
            self.emit(Op::PushEnv(size));
        }
        match left {
            ForInit::Var(declaration) => {
                if let Some(declarator) = self.list(declaration.declarations).first() {
                    self.bind_pattern(self.var_declarator(*declarator).pattern, BindingMode::Auto)?;
                }
            }
            ForInit::Expr(expression) => {
                self.compile_assignment_target_store(expression)?;
            }
        }
        let label = self.pending_label.take();
        let break_context = BreakContext {
            label: label.clone(),
            env_depth: outer_depth,
            stack_cleanup: 1,
            try_depth: self.try_depth,
            jumps: Vec::new(),
        };
        let loop_env_depth = if flat_scope {
            self.local_frames.len()
        } else {
            outer_depth
        };
        let loop_context = LoopContext {
            label,
            exit_cleanup: 1,
            break_index: self.breakables.len(),
            env_depth: loop_env_depth,
            stack_cleanup: 0,
            try_depth: self.try_depth,
            continue_target: Some(start),
            continue_jumps: Vec::new(),
        };
        self.breakables.push(break_context);
        self.loops.push(loop_context);
        self.compile_statement(body)?;
        let loop_context = self.loops.pop().unwrap();
        let break_context = self.breakables.pop().unwrap();
        if lexical && captured {
            self.emit(Op::PopEnv);
            self.local_frames.pop();
        }
        self.emit(Op::Jump(start as u32));
        let pop_pc = self.position();
        if flat_scope {
            self.emit(Op::PopScope);
            self.local_frames.pop();
        }
        let end = self.position();
        if flat_scope {
            self.patch_jump(end_jump, pop_pc);
        } else {
            self.patch_jump(end_jump, end);
        }
        for jump in break_context.jumps {
            self.patch_jump(jump, end);
        }
        for jump in loop_context.continue_jumps {
            self.patch_jump(jump, start);
        }
        Ok(())
    }
    pub(super) fn compile_break(&mut self, label: Option<&str>) -> Result<(), ParseError> {
        let position = self
            .breakables
            .iter()
            .rposition(|context| match label {
                Some(label) => context.label.as_deref() == Some(label),
                None => true,
            })
            .ok_or_else(|| self.error("break outside of loop or switch"))?;
        let (env_depth, own_cleanup, try_depth) = {
            let context = &self.breakables[position];
            (context.env_depth, context.stack_cleanup, context.try_depth)
        };
        // Loops nested inside the break target may hold iterators on the
        // operand stack; drop those too.
        let stack_cleanup: usize = own_cleanup
            + self
                .loops
                .iter()
                .filter(|context| context.break_index > position)
                .map(|context| context.exit_cleanup)
                .sum::<usize>();
        self.emit_finalizers_until(try_depth)?;
        self.emit_cleanup(env_depth, stack_cleanup, try_depth);
        let jump = self.emit_jump(Op::Jump(0));
        self.breakables[position].jumps.push(jump);
        Ok(())
    }

    pub(super) fn compile_continue(&mut self, label: Option<&str>) -> Result<(), ParseError> {
        let position = self
            .loops
            .iter()
            .rposition(|context| match label {
                Some(label) => context.label.as_deref() == Some(label),
                None => true,
            })
            .ok_or_else(|| self.error("continue outside of loop"))?;
        let (env_depth, own_cleanup, try_depth, target) = {
            let context = &self.loops[position];
            (
                context.env_depth,
                context.stack_cleanup,
                context.try_depth,
                context.continue_target,
            )
        };
        // Continuing an outer loop exits every inner loop, so their iterators
        // must leave the operand stack.
        let stack_cleanup: usize = own_cleanup
            + self.loops[position + 1..]
                .iter()
                .map(|context| context.exit_cleanup)
                .sum::<usize>();
        self.emit_finalizers_until(try_depth)?;
        self.emit_cleanup(env_depth, stack_cleanup, try_depth);
        if let Some(target) = target {
            self.emit(Op::Jump(target as u32));
        } else {
            let jump = self.emit_jump(Op::Jump(0));
            self.loops[position].continue_jumps.push(jump);
        }
        Ok(())
    }

    pub(super) fn emit_active_finalizers(&mut self) -> Result<(), ParseError> {
        self.emit_finalizers_until(0)
    }

    pub(super) fn emit_finalizers_until(&mut self, target_depth: usize) -> Result<(), ParseError> {
        let stack = self.finally_stack.clone();
        if stack.len() <= target_depth {
            return Ok(());
        }
        for index in (target_depth..stack.len()).rev() {
            let saved = self.finally_stack.clone();
            self.finally_stack.truncate(index);
            self.compile_block(stack[index])?;
            self.finally_stack = saved;
        }
        Ok(())
    }

    pub(super) fn emit_cleanup(
        &mut self,
        env_depth: usize,
        stack_cleanup: usize,
        try_depth: usize,
    ) {
        for _ in 0..stack_cleanup {
            self.emit(Op::Pop);
        }
        for _ in try_depth..self.try_depth {
            self.emit(Op::TryEnd);
        }
        for index in (env_depth..self.local_frames.len()).rev() {
            if self.local_frames[index].env_layer {
                self.emit(Op::PopEnv);
            } else {
                self.emit(Op::PopScope);
            }
        }
    }

    pub(super) fn compile_try(
        &mut self,
        block: ListId,
        handler: Option<CatchClause>,
        finalizer: Option<ListId>,
    ) -> Result<(), ParseError> {
        let try_start = self.emit_jump(Op::TryStart(0));
        self.try_depth += 1;
        if let Some(finalizer) = finalizer {
            self.finally_stack.push(finalizer);
        }
        self.compile_statements_in_scope(block)?;
        if finalizer.is_some() {
            self.finally_stack.pop();
        }
        self.emit(Op::TryEnd);
        self.try_depth -= 1;
        let normal_jump = self.emit_jump(Op::Jump(0));
        let handler_pc = self.position();
        self.patch_jump(try_start, handler_pc);

        if let Some(handler) = handler {
            let mut frame = self.scope_frame();
            if let Some(param) = handler.param {
                for name in pattern_names(self.ast, param) {
                    frame.declare(&name);
                }
            }
            let size = frame.size;
            let has_captured = handler.param.is_some_and(|param| {
                pattern_names(self.ast, param)
                    .iter()
                    .any(|name| frame.captured_names.contains(name))
            });
            frame.env_layer = has_captured;
            if size > 0 {
                self.local_frames.push(frame);
                if has_captured {
                    self.emit(Op::PushEnv(size));
                } else {
                    self.emit(Op::PushScope(size));
                }
            }
            if let Some(param) = handler.param {
                self.bind_pattern(param, BindingMode::Auto)?;
            } else {
                self.emit(Op::Pop);
            }
            if let Some(finalizer) = finalizer {
                self.finally_stack.push(finalizer);
            }
            self.compile_statements_in_scope(handler.body)?;
            if finalizer.is_some() {
                self.finally_stack.pop();
            }
            if size > 0 {
                if has_captured {
                    self.emit(Op::PopEnv);
                } else {
                    self.emit(Op::PopScope);
                }
                self.local_frames.pop();
            }
        } else if let Some(finalizer) = finalizer {
            // An exception is on the stack. Run finally, then rethrow it.
            self.compile_statements_in_scope(finalizer)?;
            self.emit(Op::Throw);
        }

        if handler.is_some() {
            if let Some(finalizer) = finalizer {
                let finally_pc = self.position();
                self.patch_jump(normal_jump, finally_pc);
                self.compile_statements_in_scope(finalizer)?;
            } else {
                let end = self.position();
                self.patch_jump(normal_jump, end);
            }
        } else {
            let finally_pc = self.position();
            self.patch_jump(normal_jump, finally_pc);
            self.compile_statements_in_scope(finalizer.unwrap_or(ListId::EMPTY))?;
        }
        Ok(())
    }

    pub(super) fn compile_statements_in_scope(
        &mut self,
        statements: ListId,
    ) -> Result<usize, ParseError> {
        self.compile_block(statements)?;
        Ok(self.position())
    }

    pub(super) fn compile_switch(
        &mut self,
        discriminant: ExprId,
        cases: ListId,
    ) -> Result<(), ParseError> {
        let (depth, slot) = self.alloc_temp();
        self.compile_expr(discriminant)?;
        self.emit_set(depth, slot);
        let mut body_jumps = Vec::new();
        let mut default_index = None;
        let cases: Vec<SwitchCase> = self
            .list(cases)
            .iter()
            .map(|case| self.switch_case(*case))
            .collect();
        for (index, case) in cases.iter().enumerate() {
            if let Some(test) = case.test {
                self.emit_get(depth, slot);
                self.compile_expr(test)?;
                self.emit(Op::Eq);
                let skip = self.emit_jump(Op::JumpIfFalse(0));
                let jump = self.emit_jump(Op::Jump(0));
                body_jumps.push(Some(jump));
                let next = self.position();
                self.patch_jump(skip, next);
            } else {
                default_index = Some(index);
                body_jumps.push(None);
            }
        }
        let fallback = self.emit_jump(Op::Jump(0));
        let break_context = BreakContext {
            label: None,
            env_depth: self.local_frames.len(),
            stack_cleanup: 0,
            try_depth: self.try_depth,
            jumps: Vec::new(),
        };
        self.breakables.push(break_context);
        let mut body_positions = Vec::new();
        for (index, case) in cases.iter().enumerate() {
            body_positions.push(self.position());
            if let Some(jump) = body_jumps[index] {
                self.patch_jump(jump, self.position());
            }
            for statement in self.list(case.body) {
                self.compile_statement(*statement)?;
            }
        }
        let end = self.position();
        if let Some(index) = default_index {
            self.patch_jump(fallback, body_positions[index]);
        } else {
            self.patch_jump(fallback, end);
        }
        let break_context = self.breakables.pop().unwrap();
        for jump in break_context.jumps {
            self.patch_jump(jump, end);
        }
        Ok(())
    }

    pub(super) fn alloc_temp(&mut self) -> (u16, u16) {
        let name = format!("\0temp{}", self.temp_counter);
        self.temp_counter += 1;
        let slot = self.local_frames[0].declare(&name);
        let depth = (self.local_frames.len() - 1) as u16;
        (depth, slot)
    }
}
