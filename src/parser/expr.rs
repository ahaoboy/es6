//! Expression parsing: binary precedence climbing (`js_parse_expr_binary`, quickjs.c:27972), unary/postfix/left-hand-side.

use super::*;

impl<'a, 'b> Parser<'a, 'b> {
    /// Consume an identifier or private name in property position.
    fn property_name_token(&mut self) -> Result<Option<StrId>, ParseError> {
        let name = match &self.current.kind {
            TokenKind::Ident(span) => {
                let span = *span;
                self.ident_ref(span)?
            }
            TokenKind::PrivateIdent(span) => {
                let span = *span;
                self.private_ident_ref(span)?
            }
            _ => return Ok(None),
        };
        self.advance()?;
        Ok(Some(name))
    }

    pub(super) fn parse_expression(&mut self) -> Result<ExprId, ParseError> {
        let first = self.parse_assignment()?;
        if !self.eat_punct(Punct::Comma)? {
            return Ok(first);
        }
        let span = self.arena.expr_spans[first as usize];
        let base = self.scratch.len();
        self.scratch.push(first);
        loop {
            let expression = self.parse_assignment()?;
            self.scratch.push(expression);
            if !self.eat_punct(Punct::Comma)? {
                break;
            }
        }
        let expressions = self.flush_list(base);
        Ok(self
            .arena
            .push_expr(ExprKind::Sequence(expressions), span))
    }

    /// QuickJS `js_parse_assign_expr` (quickjs.c:24748).
    pub(super) fn parse_assignment(&mut self) -> Result<ExprId, ParseError> {
        if let Some(arrow) = self.try_parse_arrow()? {
            return Ok(arrow);
        }
        let left = self.parse_conditional()?;
        let op = match &self.current.kind {
            TokenKind::Punct(punct) => assign_operator(*punct),
            _ => None,
        };
        if let Some(op) = op {
            if !self.is_assignment_target(left) {
                return Err(self.error("Invalid assignment target"));
            }
            self.advance()?;
            let value = self.parse_assignment()?;
            let span = self.arena.expr_spans[left as usize]
                .join(self.arena.expr_spans[value as usize]);
            return Ok(self.arena.push_expr(
                ExprKind::Assign {
                    op,
                    target: left,
                    value,
                },
                span,
            ));
        }
        Ok(left)
    }

    pub(super) fn try_parse_arrow(&mut self) -> Result<Option<ExprId>, ParseError> {
        let span = self.span();
        if self.is_ident("async") {
            let next = self.peek();
            if next.as_ref().is_some_and(|token| {
                token.is_punct(Punct::LParen)
                    || matches!(&token.kind, TokenKind::Ident(_))
            }) {
                let checkpoint = self.checkpoint();
                self.advance()?;
                if let Some(arrow) = self.try_parse_arrow_inner(span, true)? {
                    return Ok(Some(arrow));
                }
                self.restore(checkpoint);
            }
            return Ok(None);
        }
        if let TokenKind::Ident(ident_span) = self.current.kind {
            let next = self.peek();
            if !next
                .as_ref()
                .is_some_and(|token| token.is_punct(Punct::Arrow))
            {
                return Ok(None);
            }
            let name = self.ident_ref(ident_span)?;
            let param = self.arena.push_pattern(Pattern::Ident(name));
            let base = self.scratch.len();
            self.scratch.push(param);
            let params = self.flush_list(base);
            self.advance()?;
            if !self.current.is_punct(Punct::Arrow) {
                return Ok(None);
            }
            self.advance()?;
            return Ok(Some(self.finish_arrow(span, params, false)?));
        }
        if self.current.is_punct(Punct::LParen) {
            let checkpoint = self.checkpoint();
            match self.try_parse_arrow_inner(span, false) {
                Ok(Some(arrow)) => Ok(Some(arrow)),
                _ => {
                    self.restore(checkpoint);
                    Ok(None)
                }
            }
        } else {
            Ok(None)
        }
    }

    fn finish_arrow(
        &mut self,
        span: Span,
        params: ListId,
        is_async: bool,
    ) -> Result<ExprId, ParseError> {
        let body = if self.current.is_punct(Punct::LBrace) {
            FunctionBody::Block(self.parse_block()?)
        } else {
            FunctionBody::Expr(self.parse_assignment()?)
        };
        let function = self.arena.push_function(Function {
            name: None,
            params,
            body,
            is_arrow: true,
            is_async,
            is_generator: false,
            span,
        });
        Ok(self.arena.push_expr(ExprKind::Arrow(function), span))
    }

    pub(super) fn try_parse_arrow_inner(
        &mut self,
        span: Span,
        is_async: bool,
    ) -> Result<Option<ExprId>, ParseError> {
        let params = if let TokenKind::Ident(ident_span) = &self.current.kind {
            let ident_span = *ident_span;
            let name = self.ident_ref(ident_span)?;
            let param = self.arena.push_pattern(Pattern::Ident(name));
            let base = self.scratch.len();
            self.scratch.push(param);
            let params = self.flush_list(base);
            self.advance()?;
            params
        } else if self.current.is_punct(Punct::LParen) {
            self.advance()?;
            let base = self.scratch.len();
            while !self.current.is_punct(Punct::RParen) {
                if self.eat_punct(Punct::Ellipsis)? {
                    let inner = self.parse_binding_pattern()?;
                    let rest = self.arena.push_pattern(Pattern::Rest(inner));
                    self.scratch.push(rest);
                    break;
                }
                let param = self.parse_binding_pattern_with_default()?;
                self.scratch.push(param);
                if !self.eat_punct(Punct::Comma)? {
                    break;
                }
            }
            self.expect_punct(Punct::RParen)?;
            self.flush_list(base)
        } else {
            return Ok(None);
        };
        if !self.current.is_punct(Punct::Arrow) {
            return Ok(None);
        }
        self.advance()?;
        Ok(Some(self.finish_arrow(span, params, is_async)?))
    }

    pub(super) fn parse_conditional(&mut self) -> Result<ExprId, ParseError> {
        let test = self.parse_binary(0)?;
        if !self.eat_punct(Punct::Question)? {
            return Ok(test);
        }
        let consequent = self.parse_assignment()?;
        self.expect_punct(Punct::Colon)?;
        let alternate = self.parse_assignment()?;
        let span = self.arena.expr_spans[test as usize]
            .join(self.arena.expr_spans[alternate as usize]);
        Ok(self.arena.push_expr(
            ExprKind::Conditional {
                test,
                consequent,
                alternate,
            },
            span,
        ))
    }

    /// Precedence-climbing equivalent of QuickJS' layered `js_parse_*_expr`
    /// functions; the operator table is shared with `js_parse_expr` (24732).
    pub(super) fn parse_binary(&mut self, minimum_precedence: u8) -> Result<ExprId, ParseError> {
        let mut left = self.parse_unary()?;
        while let Some((precedence, operator)) = binary_operator(&self.current, self.source) {
            if precedence < minimum_precedence {
                break;
            }
            if !self.allow_in && matches!(operator, BinaryKind::Binary(BinaryOp::In)) {
                break;
            }
            self.advance()?;
            let right_minimum = if operator == BinaryKind::Binary(BinaryOp::Exp) {
                precedence
            } else {
                precedence + 1
            };
            let right = self.parse_binary(right_minimum)?;
            let span = self.arena.expr_spans[left as usize]
                .join(self.arena.expr_spans[right as usize]);
            left = match operator {
                BinaryKind::Binary(op) => self.arena.push_expr(
                    ExprKind::Binary {
                        op,
                        left,
                        right,
                    },
                    span,
                ),
                BinaryKind::Logical(op) => self.arena.push_expr(
                    ExprKind::Logical {
                        op,
                        left,
                        right,
                    },
                    span,
                ),
            };
        }
        Ok(left)
    }

    /// QuickJS `js_parse_unary` (quickjs.c:24750).
    pub(super) fn parse_unary(&mut self) -> Result<ExprId, ParseError> {
        let span = self.span();
        let op = match &self.current.kind {
            TokenKind::Punct(Punct::Plus) => Some(UnaryOp::Plus),
            TokenKind::Punct(Punct::Minus) => Some(UnaryOp::Minus),
            TokenKind::Punct(Punct::Not) => Some(UnaryOp::Not),
            TokenKind::Punct(Punct::BitNot) => Some(UnaryOp::BitNot),
            TokenKind::Ident(ident_span) => {
                let ident_span = *ident_span;
                if self.ident_span_eq(ident_span, "typeof") {
                    Some(UnaryOp::TypeOf)
                } else if self.ident_span_eq(ident_span, "void") {
                    Some(UnaryOp::Void)
                } else if self.ident_span_eq(ident_span, "delete") {
                    Some(UnaryOp::Delete)
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(op) = op {
            self.advance()?;
            let argument = self.parse_unary()?;
            let span = span.join(self.arena.expr_spans[argument as usize]);
            return Ok(self.arena.push_expr(
                ExprKind::Unary {
                    op,
                    argument,
                },
                span,
            ));
        }
        if self.is_ident("await") {
            self.advance()?;
            let argument = self.parse_unary()?;
            let span = span.join(self.arena.expr_spans[argument as usize]);
            return Ok(self.arena.push_expr(ExprKind::Await(argument), span));
        }
        if self.is_ident("yield") && self.yield_allowed {
            // `yield` and `yield*` (ES2022 15.5.2): the operand requires no
            // line terminator, like `js_parse_assign_expr2` (quickjs.c:28240).
            let yield_line = self.current.line;
            self.advance()?;
            let delegate = self.eat_punct(Punct::Star)?;
            let same_line = self.current.line == yield_line;
            let terminator = matches!(&self.current.kind, TokenKind::Eof)
                || self.current.is_punct(Punct::Semicolon)
                || self.current.is_punct(Punct::RParen)
                || self.current.is_punct(Punct::RBracket)
                || self.current.is_punct(Punct::RBrace)
                || self.current.is_punct(Punct::Comma)
                || self.current.is_punct(Punct::Colon);
            let argument = if delegate || (same_line && !terminator) {
                Some(self.parse_assignment()?)
            } else {
                None
            };
            return Ok(self.arena.push_expr(
                if delegate {
                    ExprKind::YieldStar(argument.expect("yield* requires an operand"))
                } else {
                    ExprKind::Yield(argument)
                },
                span,
            ));
        }
        if self.current.is_punct(Punct::Inc) || self.current.is_punct(Punct::Dec) {
            let op = if self.current.is_punct(Punct::Inc) {
                UpdateOp::Increment
            } else {
                UpdateOp::Decrement
            };
            self.advance()?;
            let argument = self.parse_unary()?;
            let span = span.join(self.arena.expr_spans[argument as usize]);
            return Ok(self.arena.push_expr(
                ExprKind::Update {
                    op,
                    prefix: true,
                    argument,
                },
                span,
            ));
        }
        self.parse_postfix()
    }

    pub(super) fn parse_postfix(&mut self) -> Result<ExprId, ParseError> {
        let mut expression = self.parse_left_hand_side()?;
        if (self.current.is_punct(Punct::Inc) || self.current.is_punct(Punct::Dec))
            && self.current.line == self.previous_line
        {
            let op = if self.current.is_punct(Punct::Inc) {
                UpdateOp::Increment
            } else {
                UpdateOp::Decrement
            };
            self.advance()?;
            let span = self.arena.expr_spans[expression as usize];
            expression = self.arena.push_expr(
                ExprKind::Update {
                    op,
                    prefix: false,
                    argument: expression,
                },
                span,
            );
        }
        Ok(expression)
    }

    /// QuickJS `js_parse_postfix_expr` / `js_parse_left_hand_side_expr`
    /// (quickjs.c:25381 and 25391), including member/call chaining.
    pub(super) fn parse_left_hand_side(&mut self) -> Result<ExprId, ParseError> {
        let mut expression = if self.is_ident("new") {
            self.parse_new()?
        } else {
            self.parse_primary()?
        };
        loop {
            if self.eat_punct(Punct::QuestionDot)? {
                if self.eat_punct(Punct::LBracket)? {
                    let previous_allow_in = self.allow_in;
                    self.allow_in = true;
                    let property = self.parse_expression();
                    self.allow_in = previous_allow_in;
                    let property = property?;
                    self.expect_punct(Punct::RBracket)?;
                    let span = self.arena.expr_spans[expression as usize]
                        .join(self.arena.expr_spans[property as usize]);
                    expression = self.arena.push_expr(
                        ExprKind::Member {
                            object: expression,
                            property: MemberProperty::Computed(property),
                            optional: true,
                        },
                        span,
                    );
                } else if self.current.is_punct(Punct::LParen) {
                    let arguments = self.parse_arguments()?;
                    let span = self.arena.expr_spans[expression as usize];
                    expression = self.arena.push_expr(
                        ExprKind::Call {
                            callee: expression,
                            arguments,
                            optional: true,
                        },
                        span,
                    );
                } else {
                    let name = self.property_name_token()?.ok_or_else(|| {
                        self.error(format!(
                            "Expected property name, found {}",
                            self.description()
                        ))
                    })?;
                    let span = self.arena.expr_spans[expression as usize];
                    expression = self.arena.push_expr(
                        ExprKind::Member {
                            object: expression,
                            property: MemberProperty::Ident(name),
                            optional: true,
                        },
                        span,
                    );
                }
                continue;
            }
            if self.eat_punct(Punct::Dot)? {
                let name = self.property_name_token()?.ok_or_else(|| {
                    self.error(format!(
                        "Expected property name, found {}",
                        self.description()
                    ))
                })?;
                let span = self.arena.expr_spans[expression as usize];
                expression = self.arena.push_expr(
                    ExprKind::Member {
                        object: expression,
                        property: MemberProperty::Ident(name),
                        optional: false,
                    },
                    span,
                );
                continue;
            }
            if self.eat_punct(Punct::LBracket)? {
                let previous_allow_in = self.allow_in;
                self.allow_in = true;
                let property = self.parse_expression();
                self.allow_in = previous_allow_in;
                let property = property?;
                self.expect_punct(Punct::RBracket)?;
                let span = self.arena.expr_spans[expression as usize]
                    .join(self.arena.expr_spans[property as usize]);
                expression = self.arena.push_expr(
                    ExprKind::Member {
                        object: expression,
                        property: MemberProperty::Computed(property),
                        optional: false,
                    },
                    span,
                );
                continue;
            }
            if self.current.is_punct(Punct::LParen) {
                let arguments = self.parse_arguments()?;
                let span = self.arena.expr_spans[expression as usize];
                expression = self.arena.push_expr(
                    ExprKind::Call {
                        callee: expression,
                        arguments,
                        optional: false,
                    },
                    span,
                );
                continue;
            }
            if let TokenKind::Template(template) = &self.current.kind {
                let template = Rc::clone(template);
                self.advance()?;
                let quasis = self.template_quasis(&template)?;
                let expressions = self.parse_template_expressions(&template)?;
                let span = self.arena.expr_spans[expression as usize];
                expression = self.arena.push_expr(
                    ExprKind::TaggedTemplate {
                        tag: expression,
                        quasis,
                        expressions,
                    },
                    span,
                );
                continue;
            }
            break;
        }
        Ok(expression)
    }

    pub(super) fn parse_new(&mut self) -> Result<ExprId, ParseError> {
        let span = self.span();
        self.expect_ident("new")?;
        if self.eat_punct(Punct::Dot)? {
            let name = self.binding_ident()?;
            if self.string_value_eq(name, "target") {
                return Ok(self.arena.push_expr(
                    ExprKind::Literal(Literal::Undefined),
                    span,
                ));
            }
            return Err(self.error("Invalid new expression"));
        }
        let callee = if self.is_ident("new") {
            self.parse_new()?
        } else {
            self.parse_primary()?
        };
        let mut callee = callee;
        loop {
            if self.eat_punct(Punct::Dot)? {
                let name = self.property_name_token()?.ok_or_else(|| {
                    self.error(format!(
                        "Expected property name, found {}",
                        self.description()
                    ))
                })?;
                let span = self.arena.expr_spans[callee as usize];
                callee = self.arena.push_expr(
                    ExprKind::Member {
                        object: callee,
                        property: MemberProperty::Ident(name),
                        optional: false,
                    },
                    span,
                );
            } else if self.eat_punct(Punct::LBracket)? {
                let property = self.parse_expression()?;
                self.expect_punct(Punct::RBracket)?;
                let span = self.arena.expr_spans[callee as usize]
                    .join(self.arena.expr_spans[property as usize]);
                callee = self.arena.push_expr(
                    ExprKind::Member {
                        object: callee,
                        property: MemberProperty::Computed(property),
                        optional: false,
                    },
                    span,
                );
            } else {
                break;
            }
        }
        let arguments = if self.current.is_punct(Punct::LParen) {
            self.parse_arguments()?
        } else {
            ListId::EMPTY
        };
        let span = span.join(self.arena.expr_spans[callee as usize]);
        Ok(self.arena.push_expr(
            ExprKind::New {
                callee,
                arguments,
            },
            span,
        ))
    }

    pub(super) fn parse_arguments(&mut self) -> Result<ListId, ParseError> {
        self.expect_punct(Punct::LParen)?;
        let previous_allow_in = self.allow_in;
        self.allow_in = true;
        let base = self.scratch.len();
        let result: Result<(), ParseError> = (|| {
            while !self.current.is_punct(Punct::RParen) {
                let argument = if self.eat_punct(Punct::Ellipsis)? {
                    Argument::Spread(self.parse_assignment()?)
                } else {
                    Argument::Expr(self.parse_assignment()?)
                };
                self.scratch.push(pack_argument(argument));
                if !self.eat_punct(Punct::Comma)? {
                    break;
                }
            }
            self.expect_punct(Punct::RParen)?;
            Ok(())
        })();
        self.allow_in = previous_allow_in;
        result?;
        Ok(self.flush_list(base))
    }

    pub(super) fn parse_primary(&mut self) -> Result<ExprId, ParseError> {
        let span = self.span();
        if self.is_ident("function") {
            let function = self.parse_function_expression(false)?;
            return Ok(self
                .arena
                .push_expr(ExprKind::Function(function), span));
        }
        if self.is_ident("async")
            && let Some(next) = self.peek()
            && self.token_is_ident(&next, "function")
        {
            self.advance()?;
            let function = self.parse_function_expression(true)?;
            return Ok(self
                .arena
                .push_expr(ExprKind::Function(function), span));
        }
        if self.is_ident("class") {
            let class = self.parse_class(false)?;
            return Ok(self.arena.push_expr(ExprKind::Class(class), span));
        }
        match &self.current.kind {
            TokenKind::Number(value) => {
                let value = *value;
                self.advance()?;
                Ok(self.arena.push_expr(
                    ExprKind::Literal(Literal::Number(value)),
                    span,
                ))
            }
            TokenKind::BigInt(raw) => {
                let raw = raw.clone();
                self.advance()?;
                let value = self.arena.add_pooled_string(raw);
                Ok(self.arena.push_expr(
                    ExprKind::Literal(Literal::BigInt(value)),
                    span,
                ))
            }
            TokenKind::String(string_span) => {
                let string_span = *string_span;
                let value = self.string_ref(string_span)?;
                self.advance()?;
                Ok(self.arena.push_expr(
                    ExprKind::Literal(Literal::String(value)),
                    span,
                ))
            }
            TokenKind::Punct(Punct::Slash | Punct::DivAssign) => {
                self.peeked = None;
                let kind = self.lexer.rescan_regex(
                    self.current.start,
                    self.current.line,
                    self.current.column,
                )?;
                let TokenKind::Regex { source, flags } = kind else {
                    return Err(self.error("Invalid regular expression"));
                };
                let source = self.arena.add_span_string(source.start, source.end);
                let flags = self.arena.add_span_string(flags.start, flags.end);
                self.current.end = self.lexer.offset();
                self.advance()?;
                Ok(self.arena.push_expr(
                    ExprKind::Literal(Literal::Regex { source, flags }),
                    span,
                ))
            }
            TokenKind::Template(template) => {
                let template = Rc::clone(template);
                self.advance()?;
                let quasis = self.template_quasis(&template)?;
                let expressions = self.parse_template_expressions(&template)?;
                Ok(self.arena.push_expr(
                    ExprKind::Template {
                        quasis,
                        expressions,
                    },
                    span,
                ))
            }
            TokenKind::PrivateIdent(ident_span) => {
                // A bare private name is only meaningful as the left operand
                // of `#name in object`; lower it to its internal key.
                let ident_span = *ident_span;
                let name = self.private_ident_ref(ident_span)?;
                self.advance()?;
                Ok(self.arena.push_expr(
                    ExprKind::Literal(Literal::String(name)),
                    span,
                ))
            }
            TokenKind::Ident(ident_span) => {
                let ident_span = *ident_span;
                if self.ident_span_eq(ident_span, "true") {
                    self.advance()?;
                    return Ok(self.arena.push_expr(
                        ExprKind::Literal(Literal::Bool(true)),
                        span,
                    ));
                }
                if self.ident_span_eq(ident_span, "false") {
                    self.advance()?;
                    return Ok(self.arena.push_expr(
                        ExprKind::Literal(Literal::Bool(false)),
                        span,
                    ));
                }
                if self.ident_span_eq(ident_span, "null") {
                    self.advance()?;
                    return Ok(self.arena.push_expr(
                        ExprKind::Literal(Literal::Null),
                        span,
                    ));
                }
                if self.ident_span_eq(ident_span, "this") {
                    self.advance()?;
                    return Ok(self.arena.push_expr(ExprKind::This, span));
                }
                let name = self.ident_ref(ident_span)?;
                self.advance()?;
                Ok(self.arena.push_expr(ExprKind::Ident(name), span))
            }
            TokenKind::Punct(Punct::LParen) => {
                self.advance()?;
                let previous_allow_in = self.allow_in;
                self.allow_in = true;
                let expression = self.parse_expression();
                self.allow_in = previous_allow_in;
                let expression = expression?;
                self.expect_punct(Punct::RParen)?;
                Ok(expression)
            }
            TokenKind::Punct(Punct::LBracket) => self.parse_array_literal(),
            TokenKind::Punct(Punct::LBrace) => self.parse_object_literal(),
            _ => Err(self.error(format!("Unexpected token {}", self.description()))),
        }
    }

    /// QuickJS `js_parse_array_literal` (quickjs.c:26098).
    pub(super) fn parse_array_literal(&mut self) -> Result<ExprId, ParseError> {
        let span = self.span();
        self.expect_punct(Punct::LBracket)?;
        let base = self.scratch.len();
        while !self.current.is_punct(Punct::RBracket) {
            if self.eat_punct(Punct::Comma)? {
                self.scratch
                    .push(pack_array_element(ArrayElement::Hole));
                continue;
            }
            let element = if self.eat_punct(Punct::Ellipsis)? {
                ArrayElement::Spread(self.parse_assignment()?)
            } else {
                ArrayElement::Expr(self.parse_assignment()?)
            };
            self.scratch.push(pack_array_element(element));
            if !self.eat_punct(Punct::Comma)? {
                break;
            }
        }
        self.expect_punct(Punct::RBracket)?;
        let elements = self.flush_list(base);
        Ok(self.arena.push_expr(ExprKind::Array(elements), span))
    }

    /// QuickJS `js_parse_object_literal` (quickjs.c:25264).
    pub(super) fn parse_object_literal(&mut self) -> Result<ExprId, ParseError> {
        let span = self.span();
        self.expect_punct(Punct::LBrace)?;
        let base = self.scratch.len();
        while !self.current.is_punct(Punct::RBrace) {
            if self.eat_punct(Punct::Ellipsis)? {
                let value = self.parse_assignment()?;
                let index = self.arena.object_properties.len() as u32;
                self.arena
                    .object_properties
                    .push(ObjectProperty::Spread(value));
                self.scratch.push(index);
                if !self.eat_punct(Punct::Comma)? {
                    break;
                }
                continue;
            }
            let mut is_async = false;
            if self.is_ident("async")
                && let Some(next) = self.peek()
                && (matches!(
                    &next.kind,
                    TokenKind::Ident(_) | TokenKind::String(_) | TokenKind::Number(_)
                ) || next.is_punct(Punct::LBracket)
                    || next.is_punct(Punct::Star))
            {
                self.advance()?;
                is_async = true;
            }
            let mut kind = MethodKind::Method;
            if self.is_ident("get") {
                if let Some(next) = self.peek()
                    && !next.is_punct(Punct::LParen)
                    && !next.is_punct(Punct::Colon)
                {
                    self.advance()?;
                    kind = MethodKind::Getter;
                }
            } else if self.is_ident("set")
                && let Some(next) = self.peek()
                && !next.is_punct(Punct::LParen)
                && !next.is_punct(Punct::Colon)
            {
                self.advance()?;
                kind = MethodKind::Setter;
            }
            let generator = self.eat_punct(Punct::Star)?;
            let key = self.parse_property_name()?;
            let property = if self.current.is_punct(Punct::LParen) {
                let function = self.parse_method(key, true, generator, is_async)?;
                ObjectProperty::Method {
                    key,
                    function,
                    kind,
                }
            } else if self.eat_punct(Punct::Colon)? {
                let value = self.parse_assignment()?;
                ObjectProperty::KeyValue { key, value }
            } else {
                let name = match key {
                    PropertyName::Ident(name) => name,
                    _ => return Err(self.error("Invalid shorthand property")),
                };
                ObjectProperty::Shorthand(name)
            };
            let index = self.arena.object_properties.len() as u32;
            self.arena.object_properties.push(property);
            self.scratch.push(index);
            if !self.eat_punct(Punct::Comma)? {
                break;
            }
        }
        self.expect_punct(Punct::RBrace)?;
        let properties = self.flush_list(base);
        Ok(self.arena.push_expr(ExprKind::Object(properties), span))
    }
}
