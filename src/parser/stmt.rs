//! Statement parsing: `js_parse_statement_or_decl` (quickjs.c:29374).

use super::*;

impl<'a, 'b> Parser<'a, 'b> {
    fn push_import_specifier(&mut self, specifier: ImportSpecifier) {
        let index = self.arena.import_specifiers.len() as u32;
        self.arena.import_specifiers.push(specifier);
        self.scratch.push(index);
    }

    /// Static `import` declaration. Dynamic `import()` is not part of the
    /// host-module bridge and is rejected.
    fn parse_import(&mut self, span: Span) -> Result<StmtId, ParseError> {
        self.advance()?;
        let base = self.scratch.len();
        if !matches!(&self.current.kind, TokenKind::String(_)) {
            // Side-effect import: `import "fs";` skips specifiers.
            if self.eat_punct(Punct::Star)? {
                self.expect_ident("as")?;
                let local = self.binding_ident()?;
                self.push_import_specifier(ImportSpecifier::Namespace(local));
            } else if self.current.is_punct(Punct::LBrace) {
                self.advance()?;
                loop {
                    if self.current.is_punct(Punct::RBrace) {
                        self.advance()?;
                        break;
                    }
                    let imported = self.parse_import_name()?;
                    let local = if self.eat_ident("as")? {
                        self.binding_ident()?
                    } else {
                        imported
                    };
                    self.push_import_specifier(ImportSpecifier::Named { imported, local });
                    if !self.eat_punct(Punct::Comma)? {
                        self.expect_punct(Punct::RBrace)?;
                        break;
                    }
                }
            } else {
                let local = self.binding_ident()?;
                self.push_import_specifier(ImportSpecifier::Default(local));
                if self.eat_punct(Punct::Comma)? {
                    if self.eat_punct(Punct::Star)? {
                        self.expect_ident("as")?;
                        let local = self.binding_ident()?;
                        self.push_import_specifier(ImportSpecifier::Namespace(local));
                    } else if self.eat_punct(Punct::LBrace)? {
                        loop {
                            if self.current.is_punct(Punct::RBrace) {
                                self.advance()?;
                                break;
                            }
                            let imported = self.parse_import_name()?;
                            let local = if self.eat_ident("as")? {
                                self.binding_ident()?
                            } else {
                                imported
                            };
                            self.push_import_specifier(ImportSpecifier::Named { imported, local });
                            if !self.eat_punct(Punct::Comma)? {
                                self.expect_punct(Punct::RBrace)?;
                                break;
                            }
                        }
                    } else {
                        return Err(self.error("Expected `*` or `{` after default import"));
                    }
                }
            }
            self.expect_ident("from")?;
        }
        let source = match &self.current.kind {
            TokenKind::String(string_span) => {
                let string_span = *string_span;
                self.string_ref(string_span)?
            }
            _ => return Err(self.error("Expected module specifier string")),
        };
        self.advance()?;
        self.consume_semicolon()?;
        let specifiers = self.flush_list(base);
        Ok(self.arena.push_stmt(
            StmtKind::Import(ImportDecl { source, specifiers }),
            span,
        ))
    }

    fn parse_import_name(&mut self) -> Result<StrId, ParseError> {
        let name = match &self.current.kind {
            TokenKind::Ident(span) => {
                let span = *span;
                self.ident_ref(span)?
            }
            TokenKind::String(span) => {
                let span = *span;
                self.string_ref(span)?
            }
            _ => return Err(self.error("Expected import name")),
        };
        self.advance()?;
        Ok(name)
    }

    /// ES module export declaration (`ModuleItem`, ES2022 16.2.3).
    ///
    /// The module compiler turns these into assignments on the exports
    /// namespace; the parser only records what is exported.
    fn parse_export(&mut self, span: Span) -> Result<StmtId, ParseError> {
        self.advance()?;
        let kind = if self.eat_ident("default")? {
            let expression = if self.is_ident("function") {
                let span = self.span();
                let function = self.parse_function_declaration(false)?;
                self.arena
                    .push_expr(ExprKind::Function(function), span)
            } else if self.is_ident("async")
                && let Some(next) = self.peek()
                && self.token_is_ident(&next, "function")
            {
                let span = self.span();
                self.advance()?;
                let function = self.parse_function_declaration(true)?;
                self.arena
                    .push_expr(ExprKind::Function(function), span)
            } else if self.is_ident("class") {
                let span = self.span();
                let class = self.parse_class(false)?;
                self.arena.push_expr(ExprKind::Class(class), span)
            } else {
                self.parse_assignment()?
            };
            self.consume_semicolon()?;
            return Ok(self.arena.push_stmt(
                StmtKind::Export(ExportDecl {
                    kind: ExportKind::Default(expression),
                    source: None,
                }),
                span,
            ));
        } else if self.current.is_punct(Punct::Star) {
            self.advance()?;
            let alias = if self.eat_ident("as")? {
                Some(self.parse_import_name()?)
            } else {
                None
            };
            self.expect_ident("from")?;
            let source = self.module_specifier()?;
            self.consume_semicolon()?;
            return Ok(self.arena.push_stmt(
                StmtKind::Export(ExportDecl {
                    kind: ExportKind::All { alias },
                    source: Some(source),
                }),
                span,
            ));
        } else if self.current.is_punct(Punct::LBrace) {
            self.advance()?;
            let base = self.scratch.len();
            loop {
                if self.current.is_punct(Punct::RBrace) {
                    self.advance()?;
                    break;
                }
                let local = self.parse_import_name()?;
                let exported = if self.eat_ident("as")? {
                    self.parse_import_name()?
                } else {
                    local
                };
                let index = self.arena.export_specifiers.len() as u32;
                self.arena
                    .export_specifiers
                    .push(ExportSpecifier { local, exported });
                self.scratch.push(index);
                if !self.eat_punct(Punct::Comma)? {
                    self.expect_punct(Punct::RBrace)?;
                    break;
                }
            }
            let specifiers = self.flush_list(base);
            let source = if self.eat_ident("from")? {
                Some(self.module_specifier()?)
            } else {
                None
            };
            self.consume_semicolon()?;
            return Ok(self.arena.push_stmt(
                StmtKind::Export(ExportDecl {
                    kind: ExportKind::Named(specifiers),
                    source,
                }),
                span,
            ));
        } else if self.is_ident("var") || self.is_ident("let") || self.is_ident("const") {
            let kind = if self.is_ident("var") {
                VarKind::Var
            } else if self.is_ident("let") {
                VarKind::Let
            } else {
                VarKind::Const
            };
            self.advance()?;
            let declaration = self.parse_var_declarations(kind)?;
            self.consume_semicolon()?;
            let inner = self
                .arena
                .push_stmt(StmtKind::Var(declaration), span);
            StmtKind::Export(ExportDecl {
                kind: ExportKind::Declaration(inner),
                source: None,
            })
        } else if self.is_ident("function") {
            let function = self.parse_function_declaration(false)?;
            let inner = self
                .arena
                .push_stmt(StmtKind::Function(function), span);
            StmtKind::Export(ExportDecl {
                kind: ExportKind::Declaration(inner),
                source: None,
            })
        } else if self.is_ident("async")
            && let Some(next) = self.peek()
            && self.token_is_ident(&next, "function")
        {
            self.advance()?;
            let function = self.parse_function_declaration(true)?;
            let inner = self
                .arena
                .push_stmt(StmtKind::Function(function), span);
            StmtKind::Export(ExportDecl {
                kind: ExportKind::Declaration(inner),
                source: None,
            })
        } else if self.is_ident("class") {
            let class = self.parse_class(true)?;
            let inner = self.arena.push_stmt(StmtKind::Class(class), span);
            StmtKind::Export(ExportDecl {
                kind: ExportKind::Declaration(inner),
                source: None,
            })
        } else {
            return Err(self.error(format!(
                "Unexpected token after `export`: {}",
                self.description()
            )));
        };
        Ok(self.arena.push_stmt(kind, span))
    }

    fn module_specifier(&mut self) -> Result<StrId, ParseError> {
        let source = match &self.current.kind {
            TokenKind::String(string_span) => {
                let string_span = *string_span;
                self.string_ref(string_span)?
            }
            _ => return Err(self.error("Expected module specifier string")),
        };
        self.advance()?;
        Ok(source)
    }

    /// QuickJS `js_parse_statement` (quickjs.c:28756).
    pub(super) fn parse_statement(&mut self) -> Result<StmtId, ParseError> {
        let span = self.span();
        if self.is_ident("import") {
            return self.parse_import(span);
        }
        if self.is_ident("export") {
            return self.parse_export(span);
        }
        if self.current.is_punct(Punct::Semicolon) {
            self.advance()?;
            return Ok(self.arena.push_stmt(StmtKind::Empty, span));
        }
        if self.current.is_punct(Punct::LBrace) {
            let body = self.parse_block()?;
            return Ok(self.arena.push_stmt(StmtKind::Block(body), span));
        }
        if self.is_ident("var") || self.is_ident("let") || self.is_ident("const") {
            let kind = if self.is_ident("var") {
                VarKind::Var
            } else if self.is_ident("let") {
                VarKind::Let
            } else {
                VarKind::Const
            };
            if kind == VarKind::Let {
                let next = self.peek();
                let declaration = next.as_ref().is_some_and(|token| {
                    matches!(&token.kind, TokenKind::Ident(_))
                        || token.is_punct(Punct::LBracket)
                        || token.is_punct(Punct::LBrace)
                });
                if !declaration {
                    return self.parse_expression_statement();
                }
            }
            self.advance()?;
            let declaration = self.parse_var_declarations(kind)?;
            self.consume_semicolon()?;
            return Ok(self.arena.push_stmt(StmtKind::Var(declaration), span));
        }
        if self.is_ident("function") {
            let function = self.parse_function_declaration(false)?;
            return Ok(self.arena.push_stmt(StmtKind::Function(function), span));
        }
        if self.is_ident("async")
            && let Some(next) = self.peek()
            && self.token_is_ident(&next, "function")
        {
            self.advance()?;
            let function = self.parse_function_declaration(true)?;
            return Ok(self.arena.push_stmt(StmtKind::Function(function), span));
        }
        if self.is_ident("class") {
            let class = self.parse_class(true)?;
            return Ok(self.arena.push_stmt(StmtKind::Class(class), span));
        }
        if self.is_ident("if") {
            self.advance()?;
            self.expect_punct(Punct::LParen)?;
            let test = self.parse_expression()?;
            self.expect_punct(Punct::RParen)?;
            let consequent = self.parse_statement()?;
            let alternate = if self.eat_ident("else")? {
                Some(self.parse_statement()?)
            } else {
                None
            };
            return Ok(self.arena.push_stmt(
                StmtKind::If {
                    test,
                    consequent,
                    alternate,
                },
                span,
            ));
        }
        if self.is_ident("while") {
            self.advance()?;
            self.expect_punct(Punct::LParen)?;
            let test = self.parse_expression()?;
            self.expect_punct(Punct::RParen)?;
            let body = self.parse_statement()?;
            return Ok(self
                .arena
                .push_stmt(StmtKind::While { test, body }, span));
        }
        if self.is_ident("do") {
            self.advance()?;
            let body = self.parse_statement()?;
            self.expect_ident("while")?;
            self.expect_punct(Punct::LParen)?;
            let test = self.parse_expression()?;
            self.expect_punct(Punct::RParen)?;
            // The trailing semicolon of `do ... while (...)` is optional:
            // automatic semicolon insertion applies even without a line
            // terminator before the next statement.
            if self.current.is_punct(Punct::Semicolon) {
                self.advance()?;
            }
            return Ok(self
                .arena
                .push_stmt(StmtKind::DoWhile { body, test }, span));
        }
        if self.is_ident("for") {
            return self.parse_for(span);
        }
        if self.is_ident("return") {
            self.advance()?;
            let argument = if self.current.is_punct(Punct::Semicolon)
                || self.current.is_punct(Punct::RBrace)
                || matches!(self.current.kind, TokenKind::Eof)
                || self.current.line > self.previous_line
            {
                None
            } else {
                Some(self.parse_expression()?)
            };
            self.consume_semicolon()?;
            return Ok(self.arena.push_stmt(StmtKind::Return(argument), span));
        }
        if self.is_ident("break") || self.is_ident("continue") {
            let is_break = self.is_ident("break");
            self.advance()?;
            let label = if let TokenKind::Ident(ident_span) = &self.current.kind {
                let ident_span = *ident_span;
                if self.current.line == self.previous_line {
                    let name = self.ident_ref(ident_span)?;
                    self.advance()?;
                    Some(name)
                } else {
                    None
                }
            } else {
                None
            };
            self.consume_semicolon()?;
            let kind = if is_break {
                StmtKind::Break(label)
            } else {
                StmtKind::Continue(label)
            };
            return Ok(self.arena.push_stmt(kind, span));
        }
        if self.is_ident("throw") {
            self.advance()?;
            let argument = self.parse_expression()?;
            self.consume_semicolon()?;
            return Ok(self.arena.push_stmt(StmtKind::Throw(argument), span));
        }
        if self.is_ident("try") {
            self.advance()?;
            let block = self.parse_block()?;
            let handler = if self.eat_ident("catch")? {
                let param = if self.eat_punct(Punct::LParen)? {
                    let pattern = self.parse_binding_pattern()?;
                    self.expect_punct(Punct::RParen)?;
                    Some(pattern)
                } else {
                    None
                };
                let body = self.parse_block()?;
                Some(CatchClause { param, body })
            } else {
                None
            };
            let finalizer = if self.eat_ident("finally")? {
                Some(self.parse_block()?)
            } else {
                None
            };
            if handler.is_none() && finalizer.is_none() {
                return Err(self.error("Missing catch or finally"));
            }
            return Ok(self.arena.push_stmt(
                StmtKind::Try {
                    block,
                    handler,
                    finalizer,
                },
                span,
            ));
        }
        if self.is_ident("switch") {
            self.advance()?;
            self.expect_punct(Punct::LParen)?;
            let discriminant = self.parse_expression()?;
            self.expect_punct(Punct::RParen)?;
            self.expect_punct(Punct::LBrace)?;
            let cases_base = self.scratch.len();
            while !self.current.is_punct(Punct::RBrace) {
                let test = if self.eat_ident("case")? {
                    let test = self.parse_expression()?;
                    self.expect_punct(Punct::Colon)?;
                    Some(test)
                } else if self.eat_ident("default")? {
                    self.expect_punct(Punct::Colon)?;
                    None
                } else {
                    return Err(self.error("Expected `case` or `default`"));
                };
                let body_base = self.scratch.len();
                while !self.current.is_punct(Punct::RBrace)
                    && !self.is_ident("case")
                    && !self.is_ident("default")
                {
                    let statement = self.parse_statement()?;
                    self.scratch.push(statement);
                }
                let body = self.flush_list(body_base);
                let index = self.arena.switch_cases.len() as u32;
                self.arena.switch_cases.push(SwitchCase { test, body });
                self.scratch.push(index);
            }
            self.expect_punct(Punct::RBrace)?;
            let cases = self.flush_list(cases_base);
            return Ok(self.arena.push_stmt(
                StmtKind::Switch {
                    discriminant,
                    cases,
                },
                span,
            ));
        }
        if self.is_ident("debugger") {
            self.advance()?;
            self.consume_semicolon()?;
            return Ok(self.arena.push_stmt(StmtKind::Debugger, span));
        }
        if let TokenKind::Ident(ident_span) = &self.current.kind {
            let ident_span = *ident_span;
            if let Some(next) = self.peek()
                && next.is_punct(Punct::Colon)
            {
                let label = self.ident_ref(ident_span)?;
                self.advance()?;
                self.advance()?;
                let body = self.parse_statement()?;
                return Ok(self.arena.push_stmt(
                    StmtKind::Labeled { label, body },
                    span,
                ));
            }
        }
        self.parse_expression_statement()
    }

    pub(super) fn parse_expression_statement(&mut self) -> Result<StmtId, ParseError> {
        let span = self.span();
        let expression = self.parse_expression()?;
        self.consume_semicolon()?;
        Ok(self.arena.push_stmt(StmtKind::Expr(expression), span))
    }

    pub(super) fn parse_block(&mut self) -> Result<ListId, ParseError> {
        self.expect_punct(Punct::LBrace)?;
        let base = self.scratch.len();
        while !self.current.is_punct(Punct::RBrace) {
            if matches!(self.current.kind, TokenKind::Eof) {
                return Err(self.error("Unterminated block"));
            }
            let statement = self.parse_statement()?;
            self.scratch.push(statement);
        }
        self.expect_punct(Punct::RBrace)?;
        Ok(self.flush_list(base))
    }

    pub(super) fn parse_var_declarations(&mut self, kind: VarKind) -> Result<VarDecl, ParseError> {
        let base = self.scratch.len();
        loop {
            let pattern = self.parse_binding_pattern()?;
            let init = if self.eat_punct(Punct::Assign)? {
                Some(self.parse_assignment()?)
            } else {
                None
            };
            let index = self.arena.var_declarators.len() as u32;
            self.arena
                .var_declarators
                .push(VarDeclarator { pattern, init });
            self.scratch.push(index);
            if !self.eat_punct(Punct::Comma)? {
                break;
            }
        }
        let declarations = self.flush_list(base);
        Ok(VarDecl { kind, declarations })
    }

    pub(super) fn parse_for(&mut self, span: Span) -> Result<StmtId, ParseError> {
        self.advance()?;
        self.eat_ident("await")?;
        self.expect_punct(Punct::LParen)?;
        if self.current.is_punct(Punct::Semicolon) {
            self.advance()?;
            let test = if self.current.is_punct(Punct::Semicolon) {
                None
            } else {
                Some(self.parse_expression()?)
            };
            self.expect_punct(Punct::Semicolon)?;
            let update = if self.current.is_punct(Punct::RParen) {
                None
            } else {
                Some(self.parse_expression()?)
            };
            self.expect_punct(Punct::RParen)?;
            let body = self.parse_statement()?;
            return Ok(self.arena.push_stmt(
                StmtKind::For {
                    init: None,
                    test,
                    update,
                    body,
                },
                span,
            ));
        }
        let mut declaration_kind = None;
        if self.is_ident("var") || self.is_ident("let") || self.is_ident("const") {
            declaration_kind = Some(if self.is_ident("var") {
                VarKind::Var
            } else if self.is_ident("let") {
                VarKind::Let
            } else {
                VarKind::Const
            });
            self.advance()?;
        }
        let init = if let Some(kind) = declaration_kind {
            let declaration = self.parse_var_declarations(kind)?;
            if self.eat_ident("in")? {
                let left = ForInit::Var(declaration);
                let right = self.parse_expression()?;
                self.expect_punct(Punct::RParen)?;
                let body = self.parse_statement()?;
                return Ok(self.arena.push_stmt(
                    StmtKind::ForIn { left, right, body },
                    span,
                ));
            }
            if self.eat_ident("of")? {
                let left = ForInit::Var(declaration);
                let right = self.parse_expression()?;
                self.expect_punct(Punct::RParen)?;
                let body = self.parse_statement()?;
                return Ok(self.arena.push_stmt(
                    StmtKind::ForOf { left, right, body },
                    span,
                ));
            }
            ForInit::Var(declaration)
        } else {
            let previous_allow_in = self.allow_in;
            self.allow_in = false;
            let expression = self.parse_expression();
            self.allow_in = previous_allow_in;
            let expression = expression?;
            if self.eat_ident("in")? {
                let left = ForInit::Expr(expression);
                let right = self.parse_expression()?;
                self.expect_punct(Punct::RParen)?;
                let body = self.parse_statement()?;
                return Ok(self.arena.push_stmt(
                    StmtKind::ForIn { left, right, body },
                    span,
                ));
            }
            if self.eat_ident("of")? {
                let left = ForInit::Expr(expression);
                let right = self.parse_expression()?;
                self.expect_punct(Punct::RParen)?;
                let body = self.parse_statement()?;
                return Ok(self.arena.push_stmt(
                    StmtKind::ForOf { left, right, body },
                    span,
                ));
            }
            ForInit::Expr(expression)
        };
        self.expect_punct(Punct::Semicolon)?;
        let test = if self.current.is_punct(Punct::Semicolon) {
            None
        } else {
            Some(self.parse_expression()?)
        };
        self.expect_punct(Punct::Semicolon)?;
        let update = if self.current.is_punct(Punct::RParen) {
            None
        } else {
            Some(self.parse_expression()?)
        };
        self.expect_punct(Punct::RParen)?;
        let body = self.parse_statement()?;
        Ok(self.arena.push_stmt(
            StmtKind::For {
                init: Some(init),
                test,
                update,
                body,
            },
            span,
        ))
    }
}
