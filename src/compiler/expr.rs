//! Expression compilation: operators, members, calls, literals.
//!
//! Counterpart of the js_parse_expr2 family (quickjs.c:28515).

use super::*;

impl Compiler<'_> {
    /// QuickJS expression lowering from `js_parse_expr2` and the operator
    /// specific parsers (quickjs.c:28515).
    pub(super) fn compile_expr_with_inferred_name(
        &mut self,
        expression: ExprId,
        inferred_name: Option<&str>,
    ) -> Result<(), ParseError> {
        if let Some(name) = inferred_name {
            match self.expr_kind(expression) {
                ExprKind::Function(function)
                    if self.function(function).name.is_none() =>
                {
                    self.span = self.expr_span(expression);
                    let def = self.compile_child_function_with_inferred(
                        function,
                        false,
                        false,
                        false,
                        Some(name),
                    )?;
                    let constant = self.add_constant(Constant::Function(def));
                    self.emit(Op::Closure(constant));
                    return Ok(());
                }
                ExprKind::Arrow(function)
                    if self.function(function).name.is_none() =>
                {
                    self.span = self.expr_span(expression);
                    let def = self.compile_child_function_with_inferred(
                        function,
                        false,
                        false,
                        false,
                        Some(name),
                    )?;
                    let constant = self.add_constant(Constant::Function(def));
                    self.emit(Op::Closure(constant));
                    return Ok(());
                }
                _ => {}
            }
        }
        self.compile_expr(expression)
    }

    pub(super) fn compile_expr(&mut self, expression: ExprId) -> Result<(), ParseError> {
        self.span = self.expr_span(expression);
        match self.expr_kind(expression) {
            ExprKind::Literal(literal) => self.compile_literal(literal),
            ExprKind::Ident(name) => {
                let name = self.text(name);
                if let Some(reference) = self.resolve(name) {
                    self.emit_get(reference.depth, reference.slot);
                } else {
                    self.emit_get_global(name);
                }
            }
            ExprKind::This => self.emit(Op::This),
            ExprKind::Array(elements) => self.compile_array_literal(elements)?,
            ExprKind::Object(properties) => self.compile_object_literal(properties)?,
            ExprKind::Function(function) => {
                let def = self.compile_child_function(function, false, false, false)?;
                let constant = self.add_constant(Constant::Function(def));
                self.emit(Op::Closure(constant));
            }
            ExprKind::Arrow(function) => {
                let def = self.compile_child_function(function, false, false, false)?;
                let constant = self.add_constant(Constant::Function(def));
                self.emit(Op::Closure(constant));
            }
            ExprKind::Class(class) => self.compile_class(class)?,
            ExprKind::Unary { op, argument } => self.compile_unary(op, argument)?,
            ExprKind::Update {
                op,
                prefix,
                argument,
            } => self.compile_update(op, prefix, argument)?,
            ExprKind::Binary { op, left, right } => {
                let left_kind = self.expr_kind(left);
                let right_kind = self.expr_kind(right);
                // `x | 0` is the common integer-coercion idiom: emit a single
                // truncating opcode instead of pushing 0 and running the
                // generic bitwise OR.
                if op == BinaryOp::BitOr
                    && matches!(right_kind, ExprKind::Literal(Literal::Number(value)) if value == 0.0 && !value.is_sign_negative())
                {
                    self.compile_expr(left)?;
                    self.emit(Op::ToInt32);
                    return Ok(());
                }
                if op == BinaryOp::Add
                    && let ExprKind::Ident(left_name) = left_kind
                    && let Some(left_ref) = self.resolve(self.text(left_name))
                {
                    if let ExprKind::Ident(right_name) = right_kind
                        && let Some(right_ref) = self.resolve(self.text(right_name))
                    {
                        self.emit(Op::AddVars {
                            left_depth: left_ref.depth,
                            left_slot: left_ref.slot,
                            right_depth: right_ref.depth,
                            right_slot: right_ref.slot,
                        });
                        return Ok(());
                    }
                    if let ExprKind::Literal(Literal::Number(value)) = right_kind {
                        let index = self.number_constant(value);
                        self.emit(Op::AddVarConst {
                            depth: left_ref.depth,
                            slot: left_ref.slot,
                            value: index,
                        });
                        return Ok(());
                    }
                }
                if let Some(kind) = binary_kind(op)
                    && let ExprKind::Ident(left_name) = left_kind
                    && let Some(left_ref) = self.resolve(self.text(left_name))
                {
                    if let ExprKind::Ident(right_name) = right_kind
                        && let Some(right_ref) = self.resolve(self.text(right_name))
                    {
                        self.emit(Op::BinaryVars {
                            op: kind,
                            left_depth: left_ref.depth,
                            left_slot: left_ref.slot,
                            right_depth: right_ref.depth,
                            right_slot: right_ref.slot,
                        });
                        return Ok(());
                    }
                    if let ExprKind::Literal(Literal::Number(value)) = right_kind {
                        let value = self.number_constant(value);
                        self.emit(Op::BinaryVarConst {
                            op: kind,
                            depth: left_ref.depth,
                            slot: left_ref.slot,
                            value,
                        });
                        return Ok(());
                    }
                }
                let compare = match op {
                    BinaryOp::Lt => Some(CompareOp::Lt),
                    BinaryOp::Le => Some(CompareOp::Le),
                    BinaryOp::Gt => Some(CompareOp::Gt),
                    BinaryOp::Ge => Some(CompareOp::Ge),
                    _ => None,
                };
                if let Some(compare) = compare
                    && let ExprKind::Ident(left_name) = left_kind
                    && let Some(left_ref) = self.resolve(self.text(left_name))
                {
                    if let ExprKind::Ident(right_name) = right_kind
                        && let Some(right_ref) = self.resolve(self.text(right_name))
                    {
                        self.emit(Op::CompareVars {
                            op: compare,
                            left_depth: left_ref.depth,
                            left_slot: left_ref.slot,
                            right_depth: right_ref.depth,
                            right_slot: right_ref.slot,
                        });
                        return Ok(());
                    }
                    if let ExprKind::Literal(Literal::Number(value)) = right_kind {
                        let value = self.number_constant(value);
                        self.emit(Op::CompareVarConst {
                            op: compare,
                            depth: left_ref.depth,
                            slot: left_ref.slot,
                            value,
                        });
                        return Ok(());
                    }
                }
                self.compile_expr(left)?;
                self.compile_expr(right)?;
                self.emit(binary_op(op));
            }
            ExprKind::Logical { op, left, right } => {
                self.compile_expr(left)?;
                if op == LogicalOp::Nullish {
                    // Keep the left value when it is not nullish; otherwise
                    // discard it and evaluate the right operand.
                    self.emit(Op::Dup);
                    let right_jump = self.emit_jump(Op::JumpIfNullishKeep(0));
                    let end_jump = self.emit_jump(Op::Jump(0));
                    let right_target = self.position();
                    self.patch_jump(right_jump, right_target);
                    // The original value and its duplicate are both discarded.
                    self.emit(Op::Pop);
                    self.emit(Op::Pop);
                    self.compile_expr(right)?;
                    let end = self.position();
                    self.patch_jump(end_jump, end);
                } else {
                    self.emit(Op::Dup);
                    let jump = match op {
                        LogicalOp::And => self.emit_jump(Op::JumpIfFalse(0)),
                        LogicalOp::Or => self.emit_jump(Op::JumpIfTrue(0)),
                        LogicalOp::Nullish => unreachable!(),
                    };
                    self.emit(Op::Pop);
                    self.compile_expr(right)?;
                    let end = self.position();
                    self.patch_jump(jump, end);
                }
            }
            ExprKind::Assign { op, target, value } => {
                self.compile_assignment(op, target, value)?;
            }
            ExprKind::Conditional {
                test,
                consequent,
                alternate,
            } => {
                let else_jump = self.emit_test_jump(test, false)?;
                self.compile_expr(consequent)?;
                let end_jump = self.emit_jump(Op::Jump(0));
                let else_target = self.position();
                self.patch_jump(else_jump, else_target);
                self.compile_expr(alternate)?;
                let end = self.position();
                self.patch_jump(end_jump, end);
            }
            ExprKind::Sequence(expressions) => {
                let expressions = self.list(expressions);
                for (index, expression) in expressions.iter().enumerate() {
                    self.compile_expr(*expression)?;
                    if index + 1 != expressions.len() {
                        self.emit(Op::Pop);
                    }
                }
            }
            ExprKind::Member {
                object,
                property,
                optional,
            } => {
                if self.expr_has_optional(expression) && !self.chain_has_super(expression) {
                    return self.compile_optional_chain(expression, false);
                }
                if matches!(self.expr_kind(object), ExprKind::Ident(name) if self.text(name) == "super")
                    && self.super_allowed
                {
                    self.compile_member_key(property)?;
                    self.emit(Op::SuperGetProp);
                } else if optional {
                    self.compile_optional_member(object, property)?;
                } else {
                    let mut fused = false;
                    if let MemberProperty::Computed(index) = property
                        && let ExprKind::Ident(object_name) = self.expr_kind(object)
                        && let Some(object_ref) = self.resolve(self.text(object_name))
                    {
                        let index_kind = self.expr_kind(index);
                        if let ExprKind::Ident(index_name) = index_kind
                            && let Some(index_ref) = self.resolve(self.text(index_name))
                        {
                            self.emit(Op::GetIndexVar {
                                object_depth: object_ref.depth,
                                object_slot: object_ref.slot,
                                index_depth: index_ref.depth,
                                index_slot: index_ref.slot,
                            });
                            fused = true;
                        } else if let ExprKind::Update {
                            op,
                            prefix,
                            argument,
                        } = index_kind
                            && let ExprKind::Ident(index_name) = self.expr_kind(argument)
                            && let Some(index_ref) = self.resolve(self.text(index_name))
                        {
                            self.emit(Op::GetIndexUpdate {
                                object_depth: object_ref.depth,
                                object_slot: object_ref.slot,
                                index_depth: index_ref.depth,
                                index_slot: index_ref.slot,
                                delta: if matches!(op, UpdateOp::Increment) {
                                    1
                                } else {
                                    -1
                                },
                                prefix,
                            });
                            fused = true;
                        }
                    }
                    if !fused
                        && let MemberProperty::Ident(name) = property
                    {
                        let name = self.text(name);
                        if self.try_fused_member_read(object, name).is_none() {
                            self.compile_expr(object)?;
                            self.emit_get_prop_const(name);
                        }
                    } else if !fused {
                        self.compile_expr(object)?;
                        if let MemberProperty::Computed(expression) = property {
                            self.compile_expr(expression)?;
                            self.emit(Op::GetProp);
                        }
                    }
                }
            }
            ExprKind::Call {
                callee,
                arguments,
                optional,
            } => {
                if self.expr_has_optional(expression) && !self.chain_has_super(expression) {
                    return self.compile_optional_chain(expression, false);
                }
                self.compile_call(callee, arguments, false, optional, false)?;
            }
            ExprKind::New { callee, arguments } => {
                self.compile_call(callee, arguments, true, false, false)?;
            }
            ExprKind::Template {
                quasis,
                expressions,
            } => {
                let quasis = self.list(quasis);
                let expressions = self.list(expressions);
                self.push_string(quasis.first().map(|quasi| self.text(*quasi)).unwrap_or(""));
                for (index, expression) in expressions.iter().enumerate() {
                    self.compile_expr(*expression)?;
                    self.emit(Op::Add);
                    if let Some(quasi) = quasis.get(index + 1) {
                        self.push_string(self.text(*quasi));
                        self.emit(Op::Add);
                    }
                }
            }
            ExprKind::TaggedTemplate {
                tag,
                quasis,
                expressions,
            } => {
                let quasis = self.list(quasis);
                let expressions = self.list(expressions);
                self.compile_expr(tag)?;
                self.emit(Op::NewArray(0));
                for quasi in quasis {
                    self.push_string(self.text(*quasi));
                    self.emit(Op::ArrayPush);
                }
                for expression in expressions {
                    self.compile_expr(*expression)?;
                }
                self.emit(Op::Call((expressions.len() + 1) as u16));
            }
            ExprKind::Spread(expression) => {
                self.compile_expr(expression)?;
            }
            ExprKind::Await(expression) => {
                self.compile_expr(expression)?;
                self.emit(Op::Await);
            }
            ExprKind::Yield(expression) => {
                // `OP_yield` (quickjs.c:20871): the operand suspends the
                // frame; the resume label points after the yield.
                if let Some(expression) = expression {
                    self.compile_expr(expression)?;
                } else {
                    self.emit(Op::Undefined);
                }
                let jump = self.emit_jump(Op::Yield(0));
                let resume = self.position();
                self.patch_jump(jump, resume);
            }
            ExprKind::YieldStar(iterable) => {
                // `yield*` compiles inline (ES2022 15.5.2.6), like QuickJS'
                // `OP_yield_star`: two temp slots hold the inner iterator and
                // the value sent back through each `yield`. Every
                // `next(sent)` result is yielded until `done`; the inner
                // return value becomes the expression value.
                self.compile_expr(iterable)?;
                let (iter_depth, iter_slot) = self.alloc_temp();
                self.emit_set(iter_depth, iter_slot);
                let (sent_depth, sent_slot) = self.alloc_temp();
                self.emit(Op::Undefined);
                self.emit_set(sent_depth, sent_slot);
                let start = self.position();
                self.emit_get(iter_depth, iter_slot);
                self.emit(Op::Dup);
                self.emit_get_prop_const("next");
                self.emit_get(sent_depth, sent_slot);
                self.emit(Op::CallMethod(1));
                self.emit(Op::Dup);
                self.emit_get_prop_const("done");
                let done_jump = self.emit_jump(Op::JumpIfTrue(0));
                self.emit_get_prop_const("value");
                let yield_jump = self.emit_jump(Op::Yield(0));
                let resume = self.position();
                self.patch_jump(yield_jump, resume);
                // The resumed sent value is on the stack: store it back.
                self.emit_set(sent_depth, sent_slot);
                self.emit(Op::Jump(start as u32));
                let done = self.position();
                self.patch_jump(done_jump, done);
                self.emit_get_prop_const("value");
            }
        }
        Ok(())
    }

    pub(super) fn compile_literal(&mut self, literal: Literal) {
        match literal {
            Literal::Undefined => self.emit(Op::Undefined),
            Literal::Null => self.emit(Op::Null),
            Literal::Bool(true) => self.emit(Op::True),
            Literal::Bool(false) => self.emit(Op::False),
            Literal::Number(value) => {
                if value.fract() == 0.0
                    && value >= i32::MIN as f64
                    && value <= i32::MAX as f64
                {
                    self.emit(Op::PushInt(value as i32));
                } else {
                    let index = self.number_constant(value);
                    self.emit(Op::PushConst(index));
                }
            }
            Literal::BigInt(value) => {
                let text = self.text(value);
                let bigint = crate::bigint::BigInt::from_literal(text)
                    .expect("BigInt literal validated by lexer");
                let index = self.add_constant(Constant::BigInt(bigint));
                self.emit(Op::PushConst(index));
            }
            Literal::String(value) => {
                let index = self.add_constant(Constant::String(crate::string::JsString::from(
                    self.text(value),
                )));
                self.emit(Op::PushConst(index));
            }
            Literal::Regex { source, flags } => {
                let index = self.add_constant(Constant::Regex {
                    source: Rc::from(self.text(source)),
                    flags: Rc::from(self.text(flags)),
                });
                self.emit(Op::PushConst(index));
            }
        }
    }

    pub(super) fn compile_array_literal(&mut self, elements: ListId) -> Result<(), ParseError> {
        self.emit(Op::NewArray(0));
        for element in self.list(elements) {
            match unpack_array_element(*element) {
                ArrayElement::Hole => {
                    self.emit(Op::Undefined);
                    self.emit(Op::ArrayPush);
                }
                ArrayElement::Expr(expression) => {
                    self.compile_expr(expression)?;
                    self.emit(Op::ArrayPush);
                }
                ArrayElement::Spread(expression) => {
                    self.compile_expr(expression)?;
                    self.emit(Op::ArraySpread);
                }
            }
        }
        Ok(())
    }

    pub(super) fn compile_object_literal(
        &mut self,
        properties: ListId,
    ) -> Result<(), ParseError> {
        let properties = self.list(properties);
        if !properties.is_empty() {
            let mut keys = Vec::with_capacity(properties.len());
            let mut static_keys = true;
            for property in properties {
                match self.object_property(*property) {
                    ObjectProperty::KeyValue { key, .. } => {
                        if let Some(name) = static_property_name(self.ast, key) {
                            keys.push(crate::string::JsString::from(name.as_str()));
                        } else {
                            static_keys = false;
                            break;
                        }
                    }
                    ObjectProperty::Shorthand(name) => {
                        keys.push(crate::string::JsString::from(self.text(name)));
                    }
                    _ => {
                        static_keys = false;
                        break;
                    }
                }
            }
            if static_keys {
                for property in properties {
                    match self.object_property(*property) {
                        ObjectProperty::KeyValue { key, value } => {
                            let inferred = static_property_name(self.ast, key);
                            self.compile_expr_with_inferred_name(value, inferred.as_deref())?;
                        }
                        ObjectProperty::Shorthand(name) => {
                            let name = self.text(name);
                            self.emit_ident_load(name);
                        }
                        _ => unreachable!(),
                    }
                }
                let prop_keys: Vec<crate::object::PropKey> = keys
                    .iter()
                    .map(|key| crate::object::key_from_string(key.clone()))
                    .collect();
                let template = Rc::new(crate::object::LiteralTemplate::new(&prop_keys));
                let template = self.add_constant(Constant::ObjectTemplate(template));
                self.emit(Op::NewObjectFrom {
                    template,
                    count: properties.len() as u16,
                });
                return Ok(());
            }
        }
        self.emit(Op::NewObject);
        for property in properties {
            match self.object_property(*property) {
                ObjectProperty::Spread(expression) => {
                    self.compile_expr(expression)?;
                    self.emit(Op::ObjectSpread);
                }
                ObjectProperty::Shorthand(name_id) => {
                    let name = self.text(name_id);
                    self.emit(Op::Dup);
                    self.compile_key_name(PropertyName::Ident(name_id))?;
                    if let Some(reference) = self.resolve(name) {
                        self.emit_get(reference.depth, reference.slot);
                    } else {
                        self.emit_get_global(name);
                    }
                    self.emit(Op::SetPropKeep);
                }
                ObjectProperty::KeyValue { key, value } => {
                    self.emit(Op::Dup);
                    let inferred = match key {
                        PropertyName::Ident(id) | PropertyName::String(id) => {
                            Some(self.text(id).to_string())
                        }
                        _ => None,
                    };
                    self.compile_key_name(key)?;
                    self.compile_expr_with_inferred_name(value, inferred.as_deref())?;
                    self.emit(Op::SetPropKeep);
                }
                ObjectProperty::Method {
                    key,
                    function,
                    kind,
                } => {
                    self.emit(Op::Dup);
                    let inferred = match key {
                        PropertyName::Ident(id) | PropertyName::String(id) => {
                            Some(self.text(id).to_string())
                        }
                        _ => None,
                    };
                    self.compile_key_name(key)?;
                    let def = self.compile_child_function_with_inferred(
                        function,
                        false,
                        false,
                        false,
                        inferred.as_deref(),
                    )?;
                    let constant = self.add_constant(Constant::Function(def));
                    self.emit(Op::Closure(constant));
                    match kind {
                        MethodKind::Method => self.emit(Op::SetPropKeep),
                        MethodKind::Getter => self.emit(Op::DefineAccessor { is_getter: true }),
                        MethodKind::Setter => self.emit(Op::DefineAccessor { is_getter: false }),
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn compile_key_name(&mut self, key: PropertyName) -> Result<(), ParseError> {
        match key {
            PropertyName::Ident(value) | PropertyName::String(value) => {
                self.push_string(self.text(value));
            }
            PropertyName::Number(value) => {
                self.push_string(&format_number(value));
            }
            PropertyName::Computed(expression) => {
                self.compile_expr(expression)?;
            }
        }
        Ok(())
    }

    pub(super) fn compile_member_key(&mut self, property: MemberProperty) -> Result<(), ParseError> {
        match property {
            MemberProperty::Ident(name) => {
                self.push_string(self.text(name));
            }
            MemberProperty::Computed(expression) => {
                self.compile_expr(expression)?;
            }
        }
        Ok(())
    }

    pub(super) fn compile_optional_member(
        &mut self,
        object: ExprId,
        property: MemberProperty,
    ) -> Result<(), ParseError> {
        self.compile_expr(object)?;
        self.emit(Op::Dup);
        let nullish_jump = self.emit_jump(Op::JumpIfNullishKeep(0));
        self.compile_property_read(property)?;
        let end_jump = self.emit_jump(Op::Jump(0));
        let nullish = self.position();
        self.patch_jump(nullish_jump, nullish);
        self.emit(Op::Pop);
        self.emit(Op::Pop);
        self.emit(Op::Undefined);
        let end = self.position();
        self.patch_jump(end_jump, end);
        Ok(())
    }

    /// `object.prop` / `object[expr]` with the object already on the stack.
    fn compile_property_read(&mut self, property: MemberProperty) -> Result<(), ParseError> {
        match property {
            MemberProperty::Ident(name) => {
                self.emit_get_prop_const(self.text(name));
            }
            MemberProperty::Computed(expression) => {
                self.compile_expr(expression)?;
                self.emit(Op::GetProp);
            }
        }
        Ok(())
    }

    pub(super) fn compile_optional_member_call(
        &mut self,
        object: ExprId,
        property: MemberProperty,
        arguments: ListId,
        has_spread: bool,
    ) -> Result<(), ParseError> {
        self.compile_expr(object)?;
        self.emit(Op::Dup);
        let nullish_jump = self.emit_jump(Op::JumpIfNullishKeep(0));
        self.emit(Op::Dup);
        self.compile_property_read(property)?;
        if has_spread {
            self.compile_arguments_array(arguments)?;
            self.emit(Op::CallMethodSpread);
        } else {
            let arguments = self.list(arguments);
            for argument in arguments {
                if let Argument::Expr(expression) = unpack_argument(*argument) {
                    self.compile_expr(expression)?;
                }
            }
            self.emit(Op::CallMethod(arguments.len() as u16));
        }
        let end_jump = self.emit_jump(Op::Jump(0));
        let nullish = self.position();
        self.patch_jump(nullish_jump, nullish);
        self.emit(Op::Pop);
        self.emit(Op::Pop);
        self.emit(Op::Undefined);
        let end = self.position();
        self.patch_jump(end_jump, end);
        Ok(())
    }

    pub(super) fn compile_optional_call(
        &mut self,
        callee: ExprId,
        arguments: ListId,
        has_spread: bool,
    ) -> Result<(), ParseError> {
        if let ExprKind::Member {
            object,
            property,
            optional: false,
        } = self.expr_kind(callee)
        {
            self.compile_expr(object)?;
            self.emit(Op::Dup);
            self.compile_property_read(property)?;
            self.emit(Op::Dup);
            let nullish_jump = self.emit_jump(Op::JumpIfNullishKeep(0));
            if has_spread {
                self.compile_arguments_array(arguments)?;
                self.emit(Op::CallMethodSpread);
            } else {
                let arguments = self.list(arguments);
                for argument in arguments {
                    if let Argument::Expr(expression) = unpack_argument(*argument) {
                        self.compile_expr(expression)?;
                    }
                }
                self.emit(Op::CallMethod(arguments.len() as u16));
            }
            let end_jump = self.emit_jump(Op::Jump(0));
            let nullish = self.position();
            self.patch_jump(nullish_jump, nullish);
            self.emit(Op::Pop);
            self.emit(Op::Pop);
            self.emit(Op::Pop);
            self.emit(Op::Undefined);
            let end = self.position();
            self.patch_jump(end_jump, end);
            return Ok(());
        }
        self.compile_expr(callee)?;
        self.emit(Op::Dup);
        let nullish_jump = self.emit_jump(Op::JumpIfNullishKeep(0));
        if has_spread {
            self.compile_arguments_array(arguments)?;
            self.emit(Op::CallSpread);
        } else {
            let arguments = self.list(arguments);
            for argument in arguments {
                if let Argument::Expr(expression) = unpack_argument(*argument) {
                    self.compile_expr(expression)?;
                }
            }
            self.emit(Op::Call(arguments.len() as u16));
        }
        let end_jump = self.emit_jump(Op::Jump(0));
        let nullish = self.position();
        self.patch_jump(nullish_jump, nullish);
        self.emit(Op::Pop);
        self.emit(Op::Pop);
        self.emit(Op::Undefined);
        let end = self.position();
        self.patch_jump(end_jump, end);
        Ok(())
    }

    pub(super) fn compile_call(
        &mut self,
        callee: ExprId,
        arguments: ListId,
        is_new: bool,
        optional: bool,
        discard: bool,
    ) -> Result<(), ParseError> {
        let argument_list = self.list(arguments);
        let has_spread = argument_list.iter().any(|argument| *argument & 1 == 1);
        let callee_kind = self.expr_kind(callee);
        if optional {
            if let ExprKind::Member {
                object,
                property,
                optional: true,
            } = callee_kind
            {
                return self.compile_optional_member_call(object, property, arguments, has_spread);
            }
            return self.compile_optional_call(callee, arguments, has_spread);
        }
        if !is_new
            && self.super_allowed
            && let ExprKind::Ident(name) = callee_kind
            && self.text(name) == "super"
        {
            self.compile_arguments(arguments)?;
            self.emit(Op::SuperCall(argument_list.len() as u16));
            if discard {
                self.emit(Op::Pop);
            }
            return Ok(());
        }
        if !is_new
            && let ExprKind::Member {
                object,
                property,
                optional: true,
            } = callee_kind
        {
            return self.compile_optional_member_call(object, property, arguments, has_spread);
        }
        if !is_new
            && let ExprKind::Member {
                object, property, ..
            } = callee_kind
        {
            let object_kind = self.expr_kind(object);
            if matches!(object_kind, ExprKind::Ident(name) if self.text(name) == "super")
                && self.super_allowed
            {
                self.compile_member_key(property)?;
                if has_spread {
                    self.compile_arguments_array(arguments)?;
                    self.emit(Op::CallSuperMethodSpread);
                } else {
                    for argument in argument_list {
                        if let Argument::Expr(expression) = unpack_argument(*argument) {
                            self.compile_expr(expression)?;
                        }
                    }
                    self.emit(Op::CallSuperMethod(argument_list.len() as u16));
                    if discard {
                        self.emit(Op::Pop);
                    }
                }
                return Ok(());
            }
            // `local.method(args)` / `this.method(args)` fused calls. The
            // arguments must be side-effect free so the receiver/method
            // resolution order stays observably identical.
            if !has_spread
                && let MemberProperty::Ident(name) = property
                && argument_list.iter().all(|argument| match unpack_argument(*argument) {
                    Argument::Expr(expression) => expr_is_stable(self.ast, expression),
                    Argument::Spread(_) => false,
                })
            {
                let name = self.text(name);
                match object_kind {
                    ExprKind::Ident(object_name) => {
                        if let Some(reference) = self.resolve(self.text(object_name)) {
                            for argument in argument_list {
                                if let Argument::Expr(expression) = unpack_argument(*argument) {
                                    self.compile_expr(expression)?;
                                }
                            }
                            let key = self.string_constant(name);
                            let cache = self.add_prop_cache();
                            if discard {
                                self.emit(Op::CallVarMethodConstDiscard {
                                    depth: reference.depth,
                                    slot: reference.slot,
                                    key,
                                    cache,
                                    argc: argument_list.len() as u16,
                                });
                            } else {
                                self.emit(Op::CallVarMethodConst {
                                    depth: reference.depth,
                                    slot: reference.slot,
                                    key,
                                    cache,
                                    argc: argument_list.len() as u16,
                                });
                            }
                            return Ok(());
                        }
                    }
                    ExprKind::This => {
                        for argument in argument_list {
                            if let Argument::Expr(expression) = unpack_argument(*argument) {
                                self.compile_expr(expression)?;
                            }
                        }
                        let key = self.string_constant(name);
                        let cache = self.add_prop_cache();
                        if discard {
                            self.emit(Op::CallThisMethodConstDiscard {
                                key,
                                cache,
                                argc: argument_list.len() as u16,
                            });
                        } else {
                            self.emit(Op::CallThisMethodConst {
                                key,
                                cache,
                                argc: argument_list.len() as u16,
                            });
                        }
                        return Ok(());
                    }
                    _ => {}
                }
            }
            self.compile_expr(object)?;
            self.emit(Op::Dup);
            self.compile_property_read(property)?;
            if has_spread {
                self.compile_arguments_array(arguments)?;
                self.emit(Op::CallMethodSpread);
                if discard {
                    self.emit(Op::Pop);
                }
            } else {
                for argument in argument_list {
                    if let Argument::Expr(expression) = unpack_argument(*argument) {
                        self.compile_expr(expression)?;
                    }
                }
                self.emit(if discard {
                    Op::CallMethodDiscard(argument_list.len() as u16)
                } else {
                    Op::CallMethod(argument_list.len() as u16)
                });
            }
            return Ok(());
        }
        self.compile_expr(callee)?;
        if has_spread {
            self.compile_arguments_array(arguments)?;
            self.emit(if is_new {
                Op::NewSpread
            } else {
                Op::CallSpread
            });
            if discard {
                self.emit(Op::Pop);
            }
        } else {
            for argument in argument_list {
                if let Argument::Expr(expression) = unpack_argument(*argument) {
                    self.compile_expr(expression)?;
                }
            }
            self.emit(if is_new {
                Op::New(argument_list.len() as u16)
            } else if discard {
                Op::CallDiscard(argument_list.len() as u16)
            } else {
                Op::Call(argument_list.len() as u16)
            });
        }
        Ok(())
    }

    /// Compile an optional chain (`a?.b.c`, `a?.b()`, `a?.()`) with a single
    /// short-circuit target: a nullish link skips every remaining link and
    /// evaluates to `undefined`.
    pub(super) fn compile_optional_chain(
        &mut self,
        expression: ExprId,
        delete: bool,
    ) -> Result<(), ParseError> {
        self.span = self.expr_span(expression);
        let mut links = Vec::new();
        let mut base = expression;
        loop {
            match self.expr_kind(base) {
                ExprKind::Member {
                    object,
                    property,
                    optional,
                } => {
                    links.push(ChainLink::Member { property, optional });
                    base = object;
                }
                ExprKind::Call {
                    callee,
                    arguments,
                    optional,
                } => {
                    links.push(ChainLink::Call { arguments, optional });
                    base = callee;
                }
                _ => break,
            }
        }
        links.reverse();
        self.compile_expr(base)?;
        let mut end_jumps = Vec::new();
        if delete {
            match links.pop() {
                Some(ChainLink::Member { property, optional }) => {
                    self.compile_chain_links(&links, true, &mut end_jumps)?;
                    self.chain_delete_tail(property, optional, &mut end_jumps)?;
                }
                Some(tail @ ChainLink::Call { .. }) => {
                    links.push(tail);
                    self.compile_chain_links(&links, true, &mut end_jumps)?;
                    self.emit(Op::Pop);
                    self.emit(Op::True);
                }
                None => {
                    self.emit(Op::Pop);
                    self.emit(Op::True);
                }
            }
        } else {
            self.compile_chain_links(&links, false, &mut end_jumps)?;
        }
        let end = self.position();
        for jump in end_jumps {
            self.patch_jump(jump, end);
        }
        Ok(())
    }

    fn compile_chain_links(
        &mut self,
        links: &[ChainLink],
        short: bool,
        end_jumps: &mut Vec<usize>,
    ) -> Result<(), ParseError> {
        let mut index = 0;
        while index < links.len() {
            match links[index] {
                ChainLink::Member { property, optional } => {
                    let method = matches!(links.get(index + 1), Some(ChainLink::Call { .. }));
                    self.chain_member(property, optional, method, short, end_jumps)?;
                    if method {
                        let ChainLink::Call {
                            arguments,
                            optional,
                        } = links[index + 1]
                        else {
                            unreachable!()
                        };
                        self.chain_call(arguments, optional, true, short, end_jumps)?;
                        index += 2;
                    } else {
                        index += 1;
                    }
                }
                ChainLink::Call {
                    arguments,
                    optional,
                } => {
                    self.chain_call(arguments, optional, false, short, end_jumps)?;
                    index += 1;
                }
            }
        }
        Ok(())
    }

    /// `delete a?.b`: the short-circuit result is `true` (the deletion
    /// succeeded), and the computed key is not evaluated when the chain
    /// short-circuits.
    fn chain_delete_tail(
        &mut self,
        property: MemberProperty,
        optional: bool,
        end_jumps: &mut Vec<usize>,
    ) -> Result<(), ParseError> {
        if optional {
            self.emit(Op::Dup);
            let nullish = self.emit_jump(Op::JumpIfNullishKeep(0));
            self.compile_member_key(property)?;
            self.emit(Op::DeleteProp);
            let skip = self.emit_jump(Op::Jump(0));
            let cleanup = self.position();
            self.patch_jump(nullish, cleanup);
            self.emit(Op::Pop);
            self.emit(Op::Pop);
            self.emit(Op::True);
            end_jumps.push(self.emit_jump(Op::Jump(0)));
            let after = self.position();
            self.patch_jump(skip, after);
        } else {
            self.compile_member_key(property)?;
            self.emit(Op::DeleteProp);
        }
        Ok(())
    }

    fn chain_member(
        &mut self,
        property: MemberProperty,
        optional: bool,
        keep_receiver: bool,
        short: bool,
        end_jumps: &mut Vec<usize>,
    ) -> Result<(), ParseError> {
        if optional {
            self.emit(Op::Dup);
            let nullish = self.emit_jump(Op::JumpIfNullishKeep(0));
            self.emit_member_read(property, keep_receiver)?;
            let skip = self.emit_jump(Op::Jump(0));
            let cleanup = self.position();
            self.patch_jump(nullish, cleanup);
            // The nullish path kept the object and its duplicate.
            self.emit(Op::Pop);
            self.emit(Op::Pop);
            self.emit(if short { Op::True } else { Op::Undefined });
            end_jumps.push(self.emit_jump(Op::Jump(0)));
            let after = self.position();
            self.patch_jump(skip, after);
        } else {
            self.emit_member_read(property, keep_receiver)?;
        }
        Ok(())
    }

    fn emit_member_read(
        &mut self,
        property: MemberProperty,
        keep_receiver: bool,
    ) -> Result<(), ParseError> {
        if keep_receiver {
            self.emit(Op::Dup);
        }
        self.compile_property_read(property)
    }

    fn chain_call(
        &mut self,
        arguments: ListId,
        optional: bool,
        is_method: bool,
        short: bool,
        end_jumps: &mut Vec<usize>,
    ) -> Result<(), ParseError> {
        if optional {
            self.emit(Op::Dup);
            let nullish = self.emit_jump(Op::JumpIfNullishKeep(0));
            self.emit_call_arguments(arguments, is_method)?;
            let skip = self.emit_jump(Op::Jump(0));
            let cleanup = self.position();
            self.patch_jump(nullish, cleanup);
            // A method call keeps receiver + method + duplicate on the stack.
            let pops = if is_method { 3 } else { 2 };
            for _ in 0..pops {
                self.emit(Op::Pop);
            }
            self.emit(if short { Op::True } else { Op::Undefined });
            end_jumps.push(self.emit_jump(Op::Jump(0)));
            let after = self.position();
            self.patch_jump(skip, after);
        } else {
            self.emit_call_arguments(arguments, is_method)?;
        }
        Ok(())
    }

    fn emit_call_arguments(
        &mut self,
        arguments: ListId,
        is_method: bool,
    ) -> Result<(), ParseError> {
        let argument_list = self.list(arguments);
        let has_spread = argument_list.iter().any(|argument| *argument & 1 == 1);
        if has_spread {
            self.compile_arguments_array(arguments)?;
            self.emit(if is_method {
                Op::CallMethodSpread
            } else {
                Op::CallSpread
            });
        } else {
            for argument in argument_list {
                if let Argument::Expr(expression) = unpack_argument(*argument) {
                    self.compile_expr(expression)?;
                }
            }
            self.emit(if is_method {
                Op::CallMethod(argument_list.len() as u16)
            } else {
                Op::Call(argument_list.len() as u16)
            });
        }
        Ok(())
    }

    /// `local.prop` / `this.prop` superinstruction: emits the fused read and
    /// returns `Some(true)` when it applies. No operand ordering concerns
    /// exist for pure reads.
    fn try_fused_member_read(&mut self, object: ExprId, name: &str) -> Option<bool> {
        match self.expr_kind(object) {
            ExprKind::Ident(object_name) => {
                let object_name = self.text(object_name);
                if let Some(reference) = self.resolve(object_name) {
                    let key = self.string_constant(name);
                    let cache = self.add_prop_cache();
                    self.emit(Op::GetVarPropConst {
                        depth: reference.depth,
                        slot: reference.slot,
                        key,
                        cache,
                    });
                } else {
                    let global = self.string_constant(object_name);
                    let key = self.string_constant(name);
                    let global_cache = self.add_prop_cache();
                    let prop_cache = self.add_prop_cache();
                    self.emit(Op::GetGlobalPropConst {
                        name: global,
                        key,
                        global_cache: global_cache as u16,
                        prop_cache: prop_cache as u16,
                    });
                }
                Some(true)
            }
            ExprKind::This => {
                let key = self.string_constant(name);
                let cache = self.add_prop_cache();
                self.emit(Op::GetThisPropConst { key, cache });
                Some(true)
            }
            _ => None,
        }
    }

    pub(super) fn compile_arguments(&mut self, arguments: ListId) -> Result<(), ParseError> {
        for argument in self.list(arguments) {
            match unpack_argument(*argument) {
                Argument::Expr(expression) => self.compile_expr(expression)?,
                Argument::Spread(_) => {
                    return Err(self.error("Spread argument outside call"));
                }
            }
        }
        Ok(())
    }

    pub(super) fn compile_arguments_array(
        &mut self,
        arguments: ListId,
    ) -> Result<(), ParseError> {
        self.emit(Op::NewArray(0));
        for argument in self.list(arguments) {
            match unpack_argument(*argument) {
                Argument::Expr(expression) => {
                    self.compile_expr(expression)?;
                    self.emit(Op::ArrayPush);
                }
                Argument::Spread(expression) => {
                    self.compile_expr(expression)?;
                    self.emit(Op::ArraySpread);
                }
            }
        }
        Ok(())
    }

    pub(super) fn compile_unary(&mut self, op: UnaryOp, argument: ExprId) -> Result<(), ParseError> {
        match op {
            UnaryOp::Plus => {
                self.compile_expr(argument)?;
                self.emit(Op::Pos);
            }
            UnaryOp::Minus => {
                self.compile_expr(argument)?;
                self.emit(Op::Neg);
            }
            UnaryOp::Not => {
                self.compile_expr(argument)?;
                self.emit(Op::Not);
            }
            UnaryOp::BitNot => {
                self.compile_expr(argument)?;
                self.emit(Op::BitNot);
            }
            UnaryOp::TypeOf => {
                if let ExprKind::Ident(name) = self.expr_kind(argument)
                    && self.resolve(self.text(name)).is_none()
                {
                    let name = self.string_constant(self.text(name));
                    self.emit(Op::TypeOfGlobal(name));
                    return Ok(());
                }
                self.compile_expr(argument)?;
                self.emit(Op::TypeOf);
            }
            UnaryOp::Void => {
                self.compile_expr(argument)?;
                self.emit(Op::Pop);
                self.emit(Op::Undefined);
            }
            UnaryOp::Delete => match self.expr_kind(argument) {
                ExprKind::Member {
                    object, property, ..
                } => {
                    if self.expr_has_optional(argument) && !self.chain_has_super(argument) {
                        self.compile_optional_chain(argument, true)?;
                    } else {
                        self.compile_expr(object)?;
                        self.compile_member_key(property)?;
                        self.emit(Op::DeleteProp);
                    }
                }
                ExprKind::Ident(name) => {
                    let name = self.text(name);
                    if self.resolve(name).is_none() {
                        let name = self.string_constant(name);
                        self.emit(Op::DeleteGlobal(name));
                        return Ok(());
                    }
                    self.emit(Op::False);
                }
                _ => {
                    self.compile_expr(argument)?;
                    self.emit(Op::Pop);
                    self.emit(Op::True);
                }
            },
        }
        Ok(())
    }

    pub(super) fn compile_update(
        &mut self,
        op: UpdateOp,
        prefix: bool,
        argument: ExprId,
    ) -> Result<(), ParseError> {
        let delta = if matches!(op, UpdateOp::Increment) {
            1.0
        } else {
            -1.0
        };
        match self.expr_kind(argument) {
            ExprKind::Ident(name) => {
                let name = self.text(name);
                if let Some(reference) = self.resolve(name) {
                    self.emit(if delta > 0.0 {
                        Op::IncVar {
                            depth: reference.depth,
                            slot: reference.slot,
                            prefix,
                        }
                    } else {
                        Op::DecVar {
                            depth: reference.depth,
                            slot: reference.slot,
                            prefix,
                        }
                    });
                } else if delta > 0.0 {
                    let name = self.string_constant(name);
                    self.emit(Op::IncGlobal(name, prefix));
                } else {
                    let name = self.string_constant(name);
                    self.emit(Op::DecGlobal(name, prefix));
                }
            }
            ExprKind::Member {
                object, property, ..
            } => {
                self.compile_expr(object)?;
                self.compile_member_key(property)?;
                self.emit(Op::UpdateProp { delta, prefix });
            }
            _ => return Err(self.error("Invalid update target")),
        }
        Ok(())
    }

    /// Match `(a + b) | 0` where both operands resolve to variables; the
    /// baseline loop idiom is then emitted as a single fused instruction.
    fn resolve_add_to_int32(&mut self, expression: ExprId) -> Option<(VarRef, VarRef)> {
        let ExprKind::Binary {
            op: BinaryOp::BitOr,
            left,
            right,
        } = self.expr_kind(expression)
        else {
            return None;
        };
        if !matches!(
            self.expr_kind(right),
            ExprKind::Literal(Literal::Number(value)) if value == 0.0 && !value.is_sign_negative()
        ) {
            return None;
        }
        let ExprKind::Binary {
            op: BinaryOp::Add,
            left: add_left,
            right: add_right,
        } = self.expr_kind(left)
        else {
            return None;
        };
        let ExprKind::Ident(left_name) = self.expr_kind(add_left) else {
            return None;
        };
        let ExprKind::Ident(right_name) = self.expr_kind(add_right) else {
            return None;
        };
        let left_name = self.text(left_name);
        let right_name = self.text(right_name);
        let left = self.resolve(left_name)?;
        let right = self.resolve(right_name)?;
        Some((left, right))
    }

    pub(super) fn compile_assignment(
        &mut self,
        op: AssignOp,
        target: ExprId,
        value: ExprId,
    ) -> Result<(), ParseError> {
        match self.expr_kind(target) {
            ExprKind::Ident(name) => {
                let name = self.text(name);
                let reference = self.resolve(name);
                let value_kind = self.expr_kind(value);
                if op == AssignOp::Assign {
                    if let Some(dst) = reference
                        && let Some((left, right)) = self.resolve_add_to_int32(value)
                    {
                        self.emit(Op::AddVarsToInt32Store {
                            dst_depth: dst.depth,
                            dst_slot: dst.slot,
                            left_depth: left.depth,
                            left_slot: left.slot,
                            right_depth: right.depth,
                            right_slot: right.slot,
                        });
                        return Ok(());
                    }
                    self.compile_expr(value)?;
                    self.emit(Op::Dup);
                    self.store_ident(name, BindingMode::Auto);
                    return Ok(());
                }
                if matches!(op, AssignOp::And | AssignOp::Or) {
                    self.emit_ident_load(name);
                    self.emit(Op::Dup);
                    let jump = match op {
                        AssignOp::And => self.emit_jump(Op::JumpIfFalse(0)),
                        AssignOp::Or => self.emit_jump(Op::JumpIfTrue(0)),
                        _ => unreachable!(),
                    };
                    self.emit(Op::Pop);
                    self.compile_expr(value)?;
                    self.emit(Op::Dup);
                    self.store_ident(name, BindingMode::Auto);
                    let end = self.position();
                    self.patch_jump(jump, end);
                    return Ok(());
                }
                if op == AssignOp::Nullish {
                    // Only assign when the current value is nullish; the
                    // current value is the result otherwise.
                    self.emit_ident_load(name);
                    self.emit(Op::Dup);
                    let assign_jump = self.emit_jump(Op::JumpIfNullishKeep(0));
                    let end_jump = self.emit_jump(Op::Jump(0));
                    let assign_target = self.position();
                    self.patch_jump(assign_jump, assign_target);
                    self.emit(Op::Pop);
                    self.emit(Op::Pop);
                    self.compile_expr(value)?;
                    self.emit(Op::Dup);
                    self.store_ident(name, BindingMode::Auto);
                    let end = self.position();
                    self.patch_jump(end_jump, end);
                    return Ok(());
                }
                if op == AssignOp::Add
                    && let ExprKind::Ident(source) = value_kind
                    && let Some(dst) = reference
                    && let Some(src) = self.resolve(self.text(source))
                {
                    self.emit(Op::AddVar {
                        dst_depth: dst.depth,
                        dst_slot: dst.slot,
                        src_depth: src.depth,
                        src_slot: src.slot,
                    });
                    return Ok(());
                }
                if op == AssignOp::Add
                    && let Some(dst) = reference
                    && let ExprKind::Member {
                        object,
                        property: MemberProperty::Ident(property),
                        optional: false,
                    } = value_kind
                    && let ExprKind::Ident(object_name) = self.expr_kind(object)
                    && let Some(object_ref) = self.resolve(self.text(object_name))
                    && dst.depth <= u8::MAX as u16
                    && object_ref.depth <= u8::MAX as u16
                    && self.prop_caches.len() <= u16::MAX as usize
                {
                    let key = self.string_constant(self.text(property));
                    let cache = self.add_prop_cache() as u16;
                    self.emit(Op::AddVarPropConstKeep {
                        dst_depth: dst.depth as u8,
                        dst_slot: dst.slot,
                        object_depth: object_ref.depth as u8,
                        object_slot: object_ref.slot,
                        key,
                        cache,
                    });
                    return Ok(());
                }
                if let Some(kind) = assign_binary_kind(op)
                    && let Some(dst) = reference
                {
                    if let ExprKind::Ident(source) = value_kind
                        && let Some(src) = self.resolve(self.text(source))
                    {
                        self.emit(Op::BinaryVar {
                            op: kind,
                            dst_depth: dst.depth,
                            dst_slot: dst.slot,
                            src_depth: src.depth,
                            src_slot: src.slot,
                        });
                        return Ok(());
                    }
                    if let ExprKind::Literal(Literal::Number(number)) = value_kind {
                        let value = self.number_constant(number);
                        self.emit(Op::BinaryVarConstStore {
                            op: kind,
                            depth: dst.depth,
                            slot: dst.slot,
                            value,
                        });
                        return Ok(());
                    }
                }
                self.emit_ident_load(name);
                self.compile_expr(value)?;
                self.emit(assign_binary_op(op));
                self.emit(Op::Dup);
                self.store_ident(name, BindingMode::Auto);
            }
            ExprKind::Member {
                object, property, ..
            } => {
                if matches!(op, AssignOp::And | AssignOp::Or | AssignOp::Nullish) {
                    return self.compile_logical_member_assignment(op, object, property, value);
                }
                if op == AssignOp::Assign
                    && let MemberProperty::Computed(index) = property
                    && let ExprKind::Ident(object_name) = self.expr_kind(object)
                    && let ExprKind::Ident(index_name) = self.expr_kind(index)
                    && let Some(object_ref) = self.resolve(self.text(object_name))
                    && let Some(index_ref) = self.resolve(self.text(index_name))
                    && expr_is_stable(self.ast, value)
                {
                    self.compile_expr(value)?;
                    self.emit(Op::SetIndexVar {
                        object_depth: object_ref.depth,
                        object_slot: object_ref.slot,
                        index_depth: index_ref.depth,
                        index_slot: index_ref.slot,
                    });
                    return Ok(());
                }
                // `local.prop = value` / `this.prop = value` fused stores,
                // guarded by value stability so evaluation order is intact.
                if op == AssignOp::Assign
                    && let MemberProperty::Ident(name) = property
                    && expr_is_stable(self.ast, value)
                {
                    let name = self.text(name);
                    match self.expr_kind(object) {
                        ExprKind::Ident(object_name) => {
                            if let Some(reference) = self.resolve(self.text(object_name)) {
                                self.compile_expr(value)?;
                                let key = self.string_constant(name);
                                let cache = self.add_prop_cache();
                                self.emit(Op::SetVarPropConstKeep {
                                    depth: reference.depth,
                                    slot: reference.slot,
                                    key,
                                    cache,
                                });
                                return Ok(());
                            }
                        }
                        ExprKind::This => {
                            self.compile_expr(value)?;
                            let key = self.string_constant(name);
                            let cache = self.add_prop_cache();
                            self.emit(Op::SetThisPropConstKeep { key, cache });
                            return Ok(());
                        }
                        _ => {}
                    }
                }
                self.compile_expr(object)?;
                if let MemberProperty::Ident(name) = property {
                    let name = self.text(name);
                    if op == AssignOp::Assign {
                        self.compile_expr(value)?;
                        self.emit_set_prop_const(name, false);
                        return Ok(());
                    }
                    self.emit(Op::Dup);
                    self.emit_get_prop_const(name);
                    self.compile_expr(value)?;
                    self.emit(assign_binary_op(op));
                    self.emit_set_prop_const(name, false);
                    return Ok(());
                }
                self.compile_member_key(property)?;
                if op == AssignOp::Assign {
                    self.compile_expr(value)?;
                    self.emit(Op::SetProp);
                    return Ok(());
                }
                self.emit(Op::Dup2);
                self.emit(Op::GetProp);
                self.compile_expr(value)?;
                self.emit(assign_binary_op(op));
                self.emit(Op::SetProp);
            }
            ExprKind::Array(_) | ExprKind::Object(_) => {
                if op != AssignOp::Assign {
                    return Err(self.error("Invalid compound destructuring assignment"));
                }
                self.compile_expr(value)?;
                self.emit(Op::Dup);
                self.bind_expression_pattern(target, BindingMode::Auto)?;
            }
            _ => return Err(self.error("Invalid assignment target")),
        }
        Ok(())
    }

    /// `object[key] &&= value`, `||=` and `??=`: the receiver and computed
    /// key are evaluated once, the old value decides whether the store runs,
    /// and the expression result is the old value (short-circuit) or the new
    /// one (`AssignmentExpression`, ES2022 13.15.2).
    fn compile_logical_member_assignment(
        &mut self,
        op: AssignOp,
        object: ExprId,
        property: MemberProperty,
        value: ExprId,
    ) -> Result<(), ParseError> {
        self.compile_expr(object)?;
        let (object_depth, object_slot) = self.alloc_temp();
        self.emit_set(object_depth, object_slot);
        let key = if matches!(property, MemberProperty::Computed(_)) {
            self.compile_member_key(property)?;
            let (depth, slot) = self.alloc_temp();
            self.emit_set(depth, slot);
            Some((depth, slot))
        } else {
            None
        };

        self.emit_get(object_depth, object_slot);
        match property {
            MemberProperty::Ident(name) => {
                self.emit_get_prop_const(self.text(name));
            }
            MemberProperty::Computed(_) => {
                let (depth, slot) = key.expect("computed member has a key");
                self.emit_get(depth, slot);
                self.emit(Op::GetProp);
            }
        }

        if op == AssignOp::Nullish {
            self.emit(Op::Dup);
            let assign_jump = self.emit_jump(Op::JumpIfNullishKeep(0));
            let end_jump = self.emit_jump(Op::Jump(0));
            let assign_target = self.position();
            self.patch_jump(assign_jump, assign_target);
            self.emit(Op::Pop);
            self.emit(Op::Pop);
            self.compile_member_store_value(object_depth, object_slot, property, key, value)?;
            let end = self.position();
            self.patch_jump(end_jump, end);
        } else {
            self.emit(Op::Dup);
            let keep_jump = match op {
                AssignOp::And => self.emit_jump(Op::JumpIfFalse(0)),
                AssignOp::Or => self.emit_jump(Op::JumpIfTrue(0)),
                _ => unreachable!(),
            };
            self.emit(Op::Pop);
            self.compile_member_store_value(object_depth, object_slot, property, key, value)?;
            let end = self.position();
            self.patch_jump(keep_jump, end);
        }
        Ok(())
    }

    /// Store `value` into the receiver held in a temp slot, leaving the stored
    /// value on the stack.
    fn compile_member_store_value(
        &mut self,
        object_depth: u16,
        object_slot: u16,
        property: MemberProperty,
        key: Option<(u16, u16)>,
        value: ExprId,
    ) -> Result<(), ParseError> {
        self.compile_expr(value)?;
        let (value_depth, value_slot) = self.alloc_temp();
        self.emit_set(value_depth, value_slot);
        self.emit_get(object_depth, object_slot);
        if let Some((depth, slot)) = key {
            self.emit_get(depth, slot);
        }
        self.emit_get(value_depth, value_slot);
        match property {
            MemberProperty::Ident(name) => {
                self.emit_set_prop_const(self.text(name), false);
            }
            MemberProperty::Computed(_) => self.emit(Op::SetProp),
        }
        Ok(())
    }

    pub(super) fn compile_assignment_target_store(
        &mut self,
        target: ExprId,
    ) -> Result<(), ParseError> {
        match self.expr_kind(target) {
            ExprKind::Ident(name) => {
                self.store_ident(self.text(name), BindingMode::Auto);
            }
            ExprKind::Member {
                object, property, ..
            } => {
                let (depth, slot) = self.alloc_temp();
                self.emit_set(depth, slot);
                self.compile_expr(object)?;
                if let MemberProperty::Ident(name) = property {
                    let name = self.text(name);
                    self.emit_get(depth, slot);
                    self.emit_set_prop_const(name, false);
                } else {
                    self.compile_member_key(property)?;
                    self.emit_get(depth, slot);
                    self.emit(Op::SetProp);
                }
                self.emit(Op::Pop);
            }
            ExprKind::Array(_) | ExprKind::Object(_) => {
                self.bind_expression_pattern(target, BindingMode::Auto)?;
            }
            _ => return Err(self.error("Invalid assignment target")),
        }
        Ok(())
    }

    /// Compile an expression whose value is discarded. Returns `true` when a
    /// dedicated no-result path was emitted, avoiding the
    /// `value + Dup/Pop` round-trip for statement-level assignments and
    /// increments.
    pub(super) fn compile_discard_expr(&mut self, expression: ExprId) -> Result<bool, ParseError> {
        self.span = self.expr_span(expression);
        match self.expr_kind(expression) {
            ExprKind::Literal(_) => Ok(true),
            ExprKind::Ident(name) => Ok(self.resolve(self.text(name)).is_some()),
            ExprKind::Assign {
                op: AssignOp::Assign,
                target,
                value,
            } => {
                if let ExprKind::Ident(name) = self.expr_kind(target) {
                    let name = self.text(name);
                    if let Some(dst) = self.resolve(name)
                        && let Some((left, right)) = self.resolve_add_to_int32(value)
                    {
                        self.emit(Op::AddVarsToInt32StoreDiscard {
                            dst_depth: dst.depth,
                            dst_slot: dst.slot,
                            left_depth: left.depth,
                            left_slot: left.slot,
                            right_depth: right.depth,
                            right_slot: right.slot,
                        });
                        return Ok(true);
                    }
                    self.compile_expr(value)?;
                    self.store_ident(name, BindingMode::Auto);
                    return Ok(true);
                }
                if let ExprKind::Member {
                    object,
                    property,
                    optional: false,
                } = self.expr_kind(target)
                {
                    if let MemberProperty::Computed(index) = property
                        && let ExprKind::Ident(object_name) = self.expr_kind(object)
                        && let ExprKind::Ident(index_name) = self.expr_kind(index)
                        && expr_is_stable(self.ast, value)
                        && let Some(object_ref) = self.resolve(self.text(object_name))
                        && let Some(index_ref) = self.resolve(self.text(index_name))
                    {
                        self.compile_expr(value)?;
                        self.emit(Op::SetIndexVarDiscard {
                            object_depth: object_ref.depth,
                            object_slot: object_ref.slot,
                            index_depth: index_ref.depth,
                            index_slot: index_ref.slot,
                        });
                        return Ok(true);
                    }
                    if let MemberProperty::Ident(name) = property
                        && expr_is_stable(self.ast, value)
                    {
                        let name = self.text(name);
                        match self.expr_kind(object) {
                            ExprKind::Ident(object_name) => {
                                if let Some(reference) = self.resolve(self.text(object_name)) {
                                    self.compile_expr(value)?;
                                    let key = self.string_constant(name);
                                    let cache = self.add_prop_cache();
                                    self.emit(Op::SetVarPropConstDiscard {
                                        depth: reference.depth,
                                        slot: reference.slot,
                                        key,
                                        cache,
                                    });
                                    return Ok(true);
                                }
                            }
                            ExprKind::This => {
                                self.compile_expr(value)?;
                                let key = self.string_constant(name);
                                let cache = self.add_prop_cache();
                                self.emit(Op::SetThisPropConstDiscard { key, cache });
                                return Ok(true);
                            }
                            _ => {}
                        }
                    }
                    self.compile_expr(object)?;
                    match property {
                        MemberProperty::Ident(name) => {
                            self.compile_expr(value)?;
                            let key = self.string_constant(self.text(name));
                            let cache = self.add_prop_cache();
                            self.emit(Op::SetPropConstDiscard { key, cache });
                        }
                        MemberProperty::Computed(_) => {
                            self.compile_member_key(property)?;
                            self.compile_expr(value)?;
                            self.emit(Op::SetPropKeep);
                        }
                    }
                    return Ok(true);
                }
                Ok(false)
            }
            ExprKind::Assign {
                op: AssignOp::Add,
                target,
                value,
            } => {
                let ExprKind::Ident(dst) = self.expr_kind(target) else {
                    return Ok(false);
                };
                if let ExprKind::Ident(src) = self.expr_kind(value)
                    && let Some(dst) = self.resolve(self.text(dst))
                    && let Some(src) = self.resolve(self.text(src))
                {
                    self.emit(Op::AddVarDiscard {
                        dst_depth: dst.depth,
                        dst_slot: dst.slot,
                        src_depth: src.depth,
                        src_slot: src.slot,
                    });
                    return Ok(true);
                }
                let Some(dst) = self.resolve(self.text(dst)) else {
                    return Ok(false);
                };
                let value_kind = self.expr_kind(value);
                // `local += object.prop` fuses the old-value load, property
                // read, addition and store into one dispatch.
                if let ExprKind::Member {
                    object,
                    property: MemberProperty::Ident(property),
                    optional: false,
                } = value_kind
                    && let ExprKind::Ident(object_name) = self.expr_kind(object)
                    && let Some(object_ref) = self.resolve(self.text(object_name))
                    && dst.depth <= u8::MAX as u16
                    && object_ref.depth <= u8::MAX as u16
                    && self.prop_caches.len() <= u16::MAX as usize
                {
                    let key = self.string_constant(self.text(property));
                    let cache = self.add_prop_cache() as u16;
                    self.emit(Op::AddVarPropConstDiscard {
                        dst_depth: dst.depth as u8,
                        dst_slot: dst.slot,
                        object_depth: object_ref.depth as u8,
                        object_slot: object_ref.slot,
                        key,
                        cache,
                    });
                    return Ok(true);
                }
                // General `dst += expr;`: read the old value before the RHS,
                // then combine and store without materializing the result.
                self.emit_get(dst.depth, dst.slot);
                self.compile_expr(value)?;
                self.emit(Op::BinaryVarFromStackDiscard {
                    op: BinaryKind::Add,
                    depth: dst.depth,
                    slot: dst.slot,
                });
                Ok(true)
            }
            ExprKind::Assign { op, target, value } => {
                let ExprKind::Ident(dst) = self.expr_kind(target) else {
                    return Ok(false);
                };
                let value_kind = self.expr_kind(value);
                if let Some(kind) = assign_binary_kind(op)
                    && let Some(dst) = self.resolve(self.text(dst))
                {
                    if let ExprKind::Ident(src) = value_kind
                        && let Some(src) = self.resolve(self.text(src))
                    {
                        self.emit(Op::BinaryVarDiscard {
                            op: kind,
                            dst_depth: dst.depth,
                            dst_slot: dst.slot,
                            src_depth: src.depth,
                            src_slot: src.slot,
                        });
                        return Ok(true);
                    }
                    if let ExprKind::Literal(Literal::Number(number)) = value_kind {
                        let value = self.number_constant(number);
                        self.emit(Op::BinaryVarConstStore {
                            op: kind,
                            depth: dst.depth,
                            slot: dst.slot,
                            value,
                        });
                        self.emit(Op::Pop);
                        return Ok(true);
                    }
                    // General `dst op= expr;`: read the old value before the
                    // RHS, then combine and store in one dispatch.
                    self.emit_get(dst.depth, dst.slot);
                    self.compile_expr(value)?;
                    self.emit(Op::BinaryVarFromStackDiscard {
                        op: kind,
                        depth: dst.depth,
                        slot: dst.slot,
                    });
                    return Ok(true);
                }
                Ok(false)
            }
            ExprKind::Update { op, argument, .. } => {
                let ExprKind::Ident(name) = self.expr_kind(argument) else {
                    return Ok(false);
                };
                let Some(reference) = self.resolve(self.text(name)) else {
                    return Ok(false);
                };
                self.emit(Op::UpdateVarDiscard {
                    depth: reference.depth,
                    slot: reference.slot,
                    delta: match op {
                        UpdateOp::Increment => 1,
                        UpdateOp::Decrement => -1,
                    },
                });
                Ok(true)
            }
            ExprKind::Call {
                callee,
                arguments,
                optional,
            } => {
                // Only unconditional calls can discard their result inside
                // the call opcode; optional chains keep their value on the
                // short-circuit path.
                if optional || self.callee_has_optional(callee) {
                    return Ok(false);
                }
                self.compile_call(callee, arguments, false, false, true)?;
                Ok(true)
            }
            ExprKind::Sequence(expressions) => {
                for expression in self.list(expressions) {
                    if !self.compile_discard_expr(*expression)? {
                        self.compile_expr(*expression)?;
                        self.emit(Op::Pop);
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Emit a resolved local load, specializing depth-zero slots to the
    /// compact opcode used by the hot dispatch path.
    pub(super) fn emit_get(&mut self, depth: u16, slot: u16) {
        if depth == 0 && slot & crate::bytecode::ENV_SLOT == 0 {
            self.emit(Op::GetLocal(slot));
        } else {
            self.emit(Op::GetVar { depth, slot });
        }
    }

    pub(super) fn emit_set(&mut self, depth: u16, slot: u16) {
        if depth == 0 && slot & crate::bytecode::ENV_SLOT == 0 {
            self.emit(Op::SetLocal(slot));
        } else {
            self.emit(Op::SetVar { depth, slot });
        }
    }

    pub(super) fn emit_ident_load(&mut self, name: &str) {
        if let Some(reference) = self.resolve(name) {
            self.emit_get(reference.depth, reference.slot);
        } else {
            self.emit_get_global(name);
        }
    }

    pub(super) fn store_ident(&mut self, name: &str, mode: BindingMode) {
        if let Some(reference) = self.resolve(name) {
            self.emit_set(reference.depth, reference.slot);
        } else {
            let _ = mode;
            let name = self.string_constant(name);
            self.emit(Op::SetGlobal(name));
        }
    }

    /// Whether a callee expression contains an optional-chain link. Such calls
    /// leave `undefined` on the short-circuit path, so they cannot use the
    /// result-dropping call opcodes.
    fn callee_has_optional(&self, expression: ExprId) -> bool {
        match self.expr_kind(expression) {
            ExprKind::Member {
                object,
                property,
                optional,
            } => {
                optional
                    || self.expr_has_optional(object)
                    || matches!(property, MemberProperty::Computed(inner) if self.expr_has_optional(inner))
            }
            ExprKind::Call { callee, optional, .. } => {
                optional || self.callee_has_optional(callee)
            }
            _ => false,
        }
    }

    /// Whether this expression is (part of) an optional chain.
    fn expr_has_optional(&self, expression: ExprId) -> bool {
        match self.expr_kind(expression) {
            ExprKind::Member {
                object, optional, ..
            } => optional || self.expr_has_optional(object),
            ExprKind::Call { callee, optional, .. } => {
                optional || self.expr_has_optional(callee)
            }
            _ => false,
        }
    }

    /// Optional chains starting from `super` keep using the per-link path, which
    /// already handles `super.method()`. Their `this` binding needs the receiver
    /// rules of `CallSuperMethod`, not the generic chain call.
    fn chain_has_super(&self, expression: ExprId) -> bool {
        match self.expr_kind(expression) {
            ExprKind::Member { object, .. } => {
                matches!(self.expr_kind(object), ExprKind::Ident(name) if self.text(name) == "super")
                    || self.chain_has_super(object)
            }
            ExprKind::Call { callee, .. } => self.chain_has_super(callee),
            _ => false,
        }
    }
}

/// One link of an optional chain, flattened from the innermost object to the
/// outermost call.
#[derive(Clone, Copy)]
enum ChainLink {
    Member {
        property: MemberProperty,
        optional: bool,
    },
    Call {
        arguments: ListId,
        optional: bool,
    },
}
