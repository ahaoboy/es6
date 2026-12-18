use std::fmt;
use std::rc::Rc;

use crate::ast::*;
use crate::lexer::{
    LexError, Lexer, Punct, TemplateToken, Token, TokenKind, decode_identifier,
    decode_private_ident, decode_string, decode_template_quasi,
};

#[derive(Clone, Debug)]
pub struct ParseError {
    pub message: String,
    pub line: usize,
    pub column: usize,
    pub offset: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(f, "{} at {}:{}", self.message, self.line, self.column)
        } else {
            f.write_str(&self.message)
        }
    }
}

impl From<LexError> for ParseError {
    fn from(value: LexError) -> Self {
        Self {
            message: value.message,
            line: value.line,
            column: value.column,
            offset: value.offset,
        }
    }
}

pub fn parse(source: &str) -> Result<Program, ParseError> {
    let mut arena = AstArena::new();
    let mut scratch = Vec::new();
    let body = {
        let mut parser = Parser::new(source, &mut arena, &mut scratch)?;
        parser.parse_program()?
    };
    Ok(finish_program(source, arena, body))
}

struct Checkpoint<'a> {
    arena: AstCheckpoint,
    scratch_len: usize,
    lexer: Lexer<'a>,
    peeked: Option<Result<Token, LexError>>,
    current: Token,
    previous_line: usize,
    allow_in: bool,
    yield_allowed: bool,
}

struct Parser<'a, 'b> {
    source: &'a str,
    lexer: Lexer<'a>,
    current: Token,
    /// Lookahead token already scanned by peek; dvance takes it from
    /// here instead of lexing the same bytes a second time.
    peeked: Option<Result<Token, LexError>>,
    previous_line: usize,
    allow_in: bool,
    /// `yield` parses as an operator inside generator function bodies
    /// (ES2022 15.5.2), tracked like QuickJS' func_kind checks.
    yield_allowed: bool,
    arena: &'b mut AstArena,
    scratch: &'b mut Vec<u32>,
}

impl<'a, 'b> Parser<'a, 'b> {
    fn new(
        source: &'a str,
        arena: &'b mut AstArena,
        scratch: &'b mut Vec<u32>,
    ) -> Result<Self, ParseError> {
        let mut lexer = Lexer::new(source);
        let current = lexer.next_token()?;
        Ok(Self {
            source,
            lexer,
            current,
            peeked: None,
            previous_line: 1,
            allow_in: true,
            yield_allowed: false,
            arena,
            scratch,
        })
    }

    fn new_range(
        source: &'a str,
        start: usize,
        end: usize,
        line: usize,
        column: usize,
        arena: &'b mut AstArena,
        scratch: &'b mut Vec<u32>,
    ) -> Result<Self, ParseError> {
        let mut lexer = Lexer::with_range(source, start, end, line, column);
        let current = lexer.next_token()?;
        let previous_line = current.line;
        Ok(Self {
            source,
            lexer,
            current,
            peeked: None,
            previous_line,
            allow_in: true,
            yield_allowed: false,
            arena,
            scratch,
        })
    }

    /// QuickJS `js_parse_program` (quickjs.c:37990).
    fn parse_program(&mut self) -> Result<ListId, ParseError> {
        let base = self.scratch.len();
        while !matches!(self.current.kind, TokenKind::Eof) {
            let statement = self.parse_statement()?;
            self.scratch.push(statement);
        }
        Ok(self.arena.finish_list(self.scratch, base))
    }

    fn error(&self, message: impl Into<String>) -> ParseError {
        ParseError {
            message: message.into(),
            line: self.current.line,
            column: self.current.column,
            offset: self.current.start,
        }
    }

    fn description(&self) -> String {
        self.current.description(self.source)
    }

    fn advance(&mut self) -> Result<(), ParseError> {
        self.previous_line = self.current.line;
        let next = match self.peeked.take() {
            Some(peeked) => peeked?,
            None => self.lexer.next_token()?,
        };
        self.current = next;
        Ok(())
    }

    /// Look one token ahead. The token is cached so the following `advance`
    /// does not lex it again; a lexing error is deferred to that `advance`,
    /// matching the previous behaviour where a failed lookahead read as
    /// "no token".
    fn peek(&mut self) -> Option<Token> {
        if self.peeked.is_none() {
            self.peeked = Some(self.lexer.next_token());
        }
        match self.peeked.as_ref()? {
            Ok(token) => Some(token.clone()),
            Err(_) => None,
        }
    }

    fn span(&self) -> Span {
        Span {
            start: self.current.start,
            end: self.current.end,
        }
    }

    fn token_is_ident(&self, token: &Token, name: &str) -> bool {
        token.is_ident(self.source, name)
    }

    fn is_ident(&self, name: &str) -> bool {
        self.current.is_ident(self.source, name)
    }

    fn eat_punct(&mut self, punct: Punct) -> Result<bool, ParseError> {
        if self.current.is_punct(punct) {
            self.advance()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn expect_punct(&mut self, punct: Punct) -> Result<(), ParseError> {
        if self.current.is_punct(punct) {
            self.advance()?;
            Ok(())
        } else {
            Err(self.error(format!(
                "Expected `{}`, found {}",
                punct.as_str(),
                self.description()
            )))
        }
    }

    fn eat_ident(&mut self, name: &str) -> Result<bool, ParseError> {
        if self.is_ident(name) {
            self.advance()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn expect_ident(&mut self, name: &str) -> Result<(), ParseError> {
        if self.is_ident(name) {
            self.advance()?;
            Ok(())
        } else {
            Err(self.error(format!(
                "Expected `{name}`, found {}",
                self.description()
            )))
        }
    }

    fn ident_span_eq(&self, span: Span, name: &str) -> bool {
        let raw = &self.source[span.start..span.end];
        if raw.contains('\\') {
            decode_identifier(raw).is_ok_and(|value| value == name)
        } else {
            raw == name
        }
    }

    fn string_value_eq(&self, id: StrId, expected: &str) -> bool {
        let entry = self.arena.strings[id as usize];
        if entry.start == u32::MAX {
            self.arena.pool[entry.end as usize] == expected
        } else {
            &self.source[entry.start as usize..entry.end as usize] == expected
        }
    }

    fn ident_ref(&mut self, span: Span) -> Result<StrId, ParseError> {
        let raw = &self.source[span.start..span.end];
        if raw.contains('\\') {
            let decoded = decode_identifier(raw)?;
            Ok(self.arena.add_pooled_string(decoded))
        } else {
            Ok(self.arena.add_span_string(span.start, span.end))
        }
    }

    fn string_ref(&mut self, span: Span) -> Result<StrId, ParseError> {
        let raw = &self.source[span.start..span.end];
        if raw.contains('\\') {
            let decoded = decode_string(raw)?;
            Ok(self.arena.add_pooled_string(decoded))
        } else {
            Ok(self.arena.add_span_string(span.start, span.end))
        }
    }

    fn private_ident_ref(&mut self, span: Span) -> Result<StrId, ParseError> {
        let raw = &self.source[span.start..span.end];
        let decoded = decode_private_ident(raw)?;
        Ok(self.arena.add_pooled_string(decoded))
    }

    fn binding_ident(&mut self) -> Result<StrId, ParseError> {
        match &self.current.kind {
            TokenKind::Ident(span) => {
                let span = *span;
                let name = self.ident_ref(span)?;
                self.advance()?;
                Ok(name)
            }
            _ => Err(self.error(format!(
                "Expected identifier, found {}",
                self.description()
            ))),
        }
    }

    fn flush_list(&mut self, base: usize) -> ListId {
        self.arena.finish_list(self.scratch, base)
    }

    fn checkpoint(&self) -> Checkpoint<'a> {
        Checkpoint {
            arena: self.arena.checkpoint(),
            scratch_len: self.scratch.len(),
            lexer: self.lexer,
            peeked: self.peeked.clone(),
            current: self.current.clone(),
            previous_line: self.previous_line,
            allow_in: self.allow_in,
            yield_allowed: self.yield_allowed,
        }
    }

    fn restore(&mut self, checkpoint: Checkpoint<'a>) {
        self.arena.rollback(checkpoint.arena);
        self.scratch.truncate(checkpoint.scratch_len);
        self.lexer = checkpoint.lexer;
        self.peeked = checkpoint.peeked;
        self.current = checkpoint.current;
        self.previous_line = checkpoint.previous_line;
        self.allow_in = checkpoint.allow_in;
        self.yield_allowed = checkpoint.yield_allowed;
    }

    fn consume_semicolon(&mut self) -> Result<(), ParseError> {
        if self.eat_punct(Punct::Semicolon)? {
            return Ok(());
        }
        if matches!(self.current.kind, TokenKind::Eof)
            || self.current.is_punct(Punct::RBrace)
            || self.current.line > self.previous_line
        {
            return Ok(());
        }
        Err(self.error(format!("Expected `;`, found {}", self.description())))
    }

    fn is_assignment_target(&self, expression: ExprId) -> bool {
        matches!(
            self.arena.expr_kinds[expression as usize],
            ExprKind::Ident(_)
                | ExprKind::Member { .. }
                | ExprKind::Array(_)
                | ExprKind::Object(_)
        )
    }

    fn method_name_ref(&mut self, key: PropertyName) -> Result<StrId, ParseError> {
        match key {
            PropertyName::Ident(name) | PropertyName::String(name) => Ok(name),
            PropertyName::Number(value) => {
                let name = if value.fract() == 0.0 {
                    format!("{}", value as i64)
                } else {
                    value.to_string()
                };
                Ok(self.arena.add_pooled_string(name))
            }
            PropertyName::Computed(_) => Ok(self.arena.add_pooled_string("[computed]".into())),
        }
    }

    fn template_quasis(&mut self, template: &TemplateToken) -> Result<ListId, ParseError> {
        let base = self.scratch.len();
        for span in &template.quasis {
            let raw = &self.source[span.start..span.end];
            let id = if raw.contains('\\') || raw.contains('\r') {
                let decoded = decode_template_quasi(raw)?;
                self.arena.add_pooled_string(decoded)
            } else {
                self.arena.add_span_string(span.start, span.end)
            };
            self.scratch.push(id);
        }
        Ok(self.flush_list(base))
    }

    fn parse_template_expressions(
        &mut self,
        template: &TemplateToken,
    ) -> Result<ListId, ParseError> {
        let base = self.scratch.len();
        let source = self.source;
        for expression in &template.expressions {
            let span = expression.span;
            let expression = {
                let mut parser = Parser::new_range(
                    source,
                    span.start,
                    span.end,
                    expression.line,
                    expression.column,
                    &mut *self.arena,
                    &mut *self.scratch,
                )?;
                let expression = parser.parse_expression()?;
                if !matches!(parser.current.kind, TokenKind::Eof) {
                    return Err(parser.error("Unexpected token in template expression"));
                }
                expression
            };
            self.scratch.push(expression);
        }
        Ok(self.flush_list(base))
    }
}

mod class;
mod expr;
mod function;
mod helpers;
mod stmt;

use helpers::*;
