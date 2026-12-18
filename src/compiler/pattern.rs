//! Destructuring binding compilation, mirroring the js_parse_destructuring_element
//! emission of QuickJS (quickjs.c:26619).

use super::*;

impl Compiler<'_> {
    pub(super) fn bind_pattern(
        &mut self,
        pattern: PatternId,
        mode: BindingMode,
    ) -> Result<(), ParseError> {
        match self.pattern(pattern) {
            Pattern::Ident(name) => {
                let name = self.text(name);
                if matches!(mode, BindingMode::Global) {
                    let name = self.string_constant(name);
                    self.emit(Op::SetGlobal(name));
                } else {
                    self.store_ident(name, mode);
                }
                Ok(())
            }
            Pattern::Assign { target, default } => {
                self.emit(Op::Dup);
                let jump = self.emit_jump(Op::JumpIfNotUndefined(0));
                self.emit(Op::Pop);
                self.compile_expr(default)?;
                let end = self.position();
                self.patch_jump(jump, end);
                self.bind_pattern(target, mode)
            }
            Pattern::Array(elements) => {
                for (index, element) in self.list(elements).iter().enumerate() {
                    if *element == NO_NODE {
                        continue;
                    }
                    let element = *element;
                    if let Pattern::Rest(inner) = self.pattern(element) {
                        self.emit(Op::ArrayRest(index as u16));
                        self.bind_pattern(inner, mode)?;
                        continue;
                    }
                    self.emit(Op::Dup);
                    self.push_string(&index.to_string());
                    self.emit(Op::GetProp);
                    self.bind_pattern(element, mode)?;
                }
                self.emit(Op::Pop);
                Ok(())
            }
            Pattern::Object(properties) => {
                let mut excluded: Vec<crate::string::JsString> = Vec::new();
                for property in self.list(properties) {
                    let property = self.object_pattern_property(*property);
                    if let PropertyName::Ident(name) = property.key
                        && self.text(name) == "..."
                    {
                        let excluded: Rc<[crate::string::JsString]> = Rc::from(excluded.clone());
                        let index = self.add_constant(Constant::Strings(excluded));
                        self.emit(Op::ObjectRest(index));
                        self.bind_pattern(property.value, mode)?;
                        continue;
                    }
                    if let Some(name) = static_property_name(self.ast, property.key) {
                        excluded.push(crate::string::JsString::from(name.as_str()));
                    }
                    self.emit(Op::Dup);
                    self.compile_key_name(property.key)?;
                    self.emit(Op::GetProp);
                    self.bind_pattern(property.value, mode)?;
                }
                self.emit(Op::Pop);
                Ok(())
            }
            Pattern::Rest(inner) => self.bind_pattern(inner, mode),
        }
    }

    /// Bind an assignment target that is written as an expression (array or
    /// object literal, possibly with defaults), the counterpart of
    /// `expression_to_pattern` without materializing pattern nodes.
    pub(super) fn bind_expression_pattern(
        &mut self,
        expression: ExprId,
        mode: BindingMode,
    ) -> Result<(), ParseError> {
        match self.expr_kind(expression) {
            ExprKind::Ident(name) => {
                let name = self.text(name);
                self.store_ident(name, mode);
                Ok(())
            }
            ExprKind::Assign {
                op: AssignOp::Assign,
                target,
                value,
            } => {
                self.emit(Op::Dup);
                let jump = self.emit_jump(Op::JumpIfNotUndefined(0));
                self.emit(Op::Pop);
                self.compile_expr(value)?;
                let end = self.position();
                self.patch_jump(jump, end);
                self.bind_expression_pattern(target, mode)
            }
            ExprKind::Array(elements) => {
                for (index, element) in self.list(elements).iter().enumerate() {
                    match unpack_array_element(*element) {
                        ArrayElement::Hole => {}
                        ArrayElement::Spread(inner) => {
                            self.emit(Op::ArrayRest(index as u16));
                            self.bind_expression_pattern(inner, mode)?;
                        }
                        ArrayElement::Expr(inner) => {
                            self.emit(Op::Dup);
                            self.push_string(&index.to_string());
                            self.emit(Op::GetProp);
                            self.bind_expression_pattern(inner, mode)?;
                        }
                    }
                }
                self.emit(Op::Pop);
                Ok(())
            }
            ExprKind::Object(properties) => {
                let mut excluded: Vec<crate::string::JsString> = Vec::new();
                for property in self.list(properties) {
                    match self.object_property(*property) {
                        ObjectProperty::Spread(inner) => {
                            let excluded: Rc<[crate::string::JsString]> = Rc::from(excluded.clone());
                            let index = self.add_constant(Constant::Strings(excluded));
                            self.emit(Op::ObjectRest(index));
                            self.bind_expression_pattern(inner, mode)?;
                        }
                        ObjectProperty::Shorthand(name) => {
                            let name = self.text(name);
                            excluded.push(crate::string::JsString::from(name));
                            self.emit(Op::Dup);
                            self.push_string(name);
                            self.emit(Op::GetProp);
                            self.store_ident(name, mode);
                        }
                        ObjectProperty::KeyValue { key, value } => {
                            if let Some(name) = static_property_name(self.ast, key) {
                                excluded.push(crate::string::JsString::from(name.as_str()));
                            }
                            self.emit(Op::Dup);
                            self.compile_key_name(key)?;
                            self.emit(Op::GetProp);
                            self.bind_expression_pattern(value, mode)?;
                        }
                        ObjectProperty::Method { .. } => {
                            return Err(self.error("Invalid destructuring target"));
                        }
                    }
                }
                self.emit(Op::Pop);
                Ok(())
            }
            _ => Err(self.error("Invalid destructuring target")),
        }
    }
}
