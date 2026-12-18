//! Function declarations/expressions and parameters: `js_parse_function_decl2` (quickjs.c:37379).

use super::*;

impl<'a, 'b> Parser<'a, 'b> {
    pub(super) fn parse_function_declaration(
        &mut self,
        is_async: bool,
    ) -> Result<FunctionId, ParseError> {
        self.parse_function_impl(is_async)
    }

    pub(super) fn parse_function_expression(
        &mut self,
        is_async: bool,
    ) -> Result<FunctionId, ParseError> {
        self.parse_function_impl(is_async)
    }

    fn parse_function_impl(&mut self, is_async: bool) -> Result<FunctionId, ParseError> {
        let span = self.span();
        self.expect_ident("function")?;
        let is_generator = self.eat_punct(Punct::Star)?;
        let name = if let TokenKind::Ident(ident_span) = &self.current.kind {
            let ident_span = *ident_span;
            let name = self.ident_ref(ident_span)?;
            self.advance()?;
            Some(name)
        } else {
            None
        };
        let saved = self.yield_allowed;
        self.yield_allowed = is_generator;
        let params = self.parse_parameters()?;
        let body = FunctionBody::Block(self.parse_block()?);
        self.yield_allowed = saved;
        Ok(self.arena.push_function(Function {
            name,
            params,
            body,
            is_arrow: false,
            is_async,
            is_generator,
            span,
        }))
    }

    pub(super) fn parse_parameters(&mut self) -> Result<ListId, ParseError> {
        self.expect_punct(Punct::LParen)?;
        let base = self.scratch.len();
        while !self.current.is_punct(Punct::RParen) {
            if self.eat_punct(Punct::Ellipsis)? {
                let inner = self.parse_binding_pattern()?;
                let pattern = self.arena.push_pattern(Pattern::Rest(inner));
                self.scratch.push(pattern);
                break;
            }
            let pattern = self.parse_binding_pattern_with_default()?;
            self.scratch.push(pattern);
            if !self.eat_punct(Punct::Comma)? {
                break;
            }
        }
        self.expect_punct(Punct::RParen)?;
        Ok(self.flush_list(base))
    }

    pub(super) fn parse_binding_pattern(&mut self) -> Result<PatternId, ParseError> {
        let pattern = if self.eat_punct(Punct::LBracket)? {
            let base = self.scratch.len();
            while !self.current.is_punct(Punct::RBracket) {
                if self.eat_punct(Punct::Comma)? {
                    self.scratch.push(NO_NODE);
                    continue;
                }
                if self.eat_punct(Punct::Ellipsis)? {
                    let inner = self.parse_binding_pattern()?;
                    let inner = self.arena.push_pattern(Pattern::Rest(inner));
                    self.scratch.push(inner);
                    break;
                }
                let element = self.parse_binding_pattern_with_default()?;
                self.scratch.push(element);
                if !self.eat_punct(Punct::Comma)? {
                    break;
                }
            }
            self.expect_punct(Punct::RBracket)?;
            let elements = self.flush_list(base);
            self.arena.push_pattern(Pattern::Array(elements))
        } else if self.eat_punct(Punct::LBrace)? {
            let base = self.scratch.len();
            while !self.current.is_punct(Punct::RBrace) {
                if self.eat_punct(Punct::Ellipsis)? {
                    let value = self.parse_binding_pattern()?;
                    let key = PropertyName::Ident(self.arena.add_static_string("..."));
                    let index = self.arena.object_pattern_properties.len() as u32;
                    self.arena
                        .object_pattern_properties
                        .push(ObjectPatternProperty { key, value });
                    self.scratch.push(index);
                    self.eat_punct(Punct::Comma)?;
                    continue;
                }
                let key = self.parse_property_name()?;
                let value = if self.eat_punct(Punct::Colon)? {
                    self.parse_binding_pattern()?
                } else {
                    match key {
                        PropertyName::Ident(name) => {
                            self.arena.push_pattern(Pattern::Ident(name))
                        }
                        _ => return Err(self.error("Invalid shorthand property pattern")),
                    }
                };
                let value = if self.eat_punct(Punct::Assign)? {
                    let default = self.parse_assignment()?;
                    self.arena.push_pattern(Pattern::Assign {
                        target: value,
                        default,
                    })
                } else {
                    value
                };
                let index = self.arena.object_pattern_properties.len() as u32;
                self.arena
                    .object_pattern_properties
                    .push(ObjectPatternProperty { key, value });
                self.scratch.push(index);
                if !self.eat_punct(Punct::Comma)? {
                    break;
                }
            }
            self.expect_punct(Punct::RBrace)?;
            let properties = self.flush_list(base);
            self.arena.push_pattern(Pattern::Object(properties))
        } else {
            let ident = self.binding_ident()?;
            self.arena.push_pattern(Pattern::Ident(ident))
        };
        Ok(pattern)
    }

    pub(super) fn parse_binding_pattern_with_default(&mut self) -> Result<PatternId, ParseError> {
        let pattern = self.parse_binding_pattern()?;
        if self.eat_punct(Punct::Assign)? {
            let default = self.parse_assignment()?;
            Ok(self.arena.push_pattern(Pattern::Assign {
                target: pattern,
                default,
            }))
        } else {
            Ok(pattern)
        }
    }
}
