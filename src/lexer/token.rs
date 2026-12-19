//! Token types. The token set mirrors the `TOK_*` enum of QuickJS
//! (quickjs.c:22100).
//!
//! Tokens are span-based: identifiers, strings, templates and regexps keep
//! source offsets instead of owning decoded `String`s. Decoding only happens
//! when a value actually contains escapes.

use std::rc::Rc;

use crate::ast::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Punct {
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Dot,
    Ellipsis,
    Semicolon,
    Comma,
    Question,
    QuestionDot,
    Colon,
    Arrow,
    Assign,
    AddAssign,
    SubAssign,
    MulAssign,
    DivAssign,
    ModAssign,
    ExpAssign,
    AndAssign,
    OrAssign,
    NullishAssign,
    ShlAssign,
    ShrAssign,
    UShrAssign,
    BitAndAssign,
    BitOrAssign,
    BitXorAssign,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Exp,
    And,
    Or,
    Nullish,
    Not,
    BitNot,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    Eq,
    Ne,
    StrictEq,
    StrictNe,
    Lt,
    Le,
    Gt,
    Ge,
    Inc,
    Dec,
}

impl Punct {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LBrace => "{",
            Self::RBrace => "}",
            Self::LParen => "(",
            Self::RParen => ")",
            Self::LBracket => "[",
            Self::RBracket => "]",
            Self::Dot => ".",
            Self::Ellipsis => "...",
            Self::Semicolon => ";",
            Self::Comma => ",",
            Self::Question => "?",
            Self::QuestionDot => "?.",
            Self::Colon => ":",
            Self::Arrow => "=>",
            Self::Assign => "=",
            Self::AddAssign => "+=",
            Self::SubAssign => "-=",
            Self::MulAssign => "*=",
            Self::DivAssign => "/=",
            Self::ModAssign => "%=",
            Self::ExpAssign => "**=",
            Self::AndAssign => "&&=",
            Self::OrAssign => "||=",
            Self::NullishAssign => "??=",
            Self::ShlAssign => "<<=",
            Self::ShrAssign => ">>=",
            Self::UShrAssign => ">>>=",
            Self::BitAndAssign => "&=",
            Self::BitOrAssign => "|=",
            Self::BitXorAssign => "^=",
            Self::Plus => "+",
            Self::Minus => "-",
            Self::Star => "*",
            Self::Slash => "/",
            Self::Percent => "%",
            Self::Exp => "**",
            Self::And => "&&",
            Self::Or => "||",
            Self::Nullish => "??",
            Self::Not => "!",
            Self::BitNot => "~",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::UShr => ">>>",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::StrictEq => "===",
            Self::StrictNe => "!==",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Inc => "++",
            Self::Dec => "--",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Eof,
    /// Raw identifier text including any unicode escapes.
    Ident(Span),
    /// Private class element name such as `#resolve`, including the `#`.
    PrivateIdent(Span),
    Number(f64),
    /// BigInt literal digits (radix prefix preserved, without the trailing `n`).
    BigInt(String),
    /// Raw string contents between the quotes (without decoding escapes).
    String(Span),
    Template(Rc<TemplateToken>),
    Regex { source: Span, flags: Span },
    Punct(Punct),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TemplateExpression {
    /// Source range of the `${...}` expression contents.
    pub span: Span,
    /// 1-based line/column at the start of the expression.
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TemplateToken {
    /// Raw contents of each template quasi.
    pub quasis: Vec<Span>,
    /// Source ranges of the `${...}` expressions.
    pub expressions: Vec<TemplateExpression>,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub column: usize,
}

impl Token {
    pub fn is_punct(&self, punct: Punct) -> bool {
        self.kind == TokenKind::Punct(punct)
    }

    pub fn is_ident(&self, source: &str, name: &str) -> bool {
        match self.kind {
            TokenKind::Ident(span) => {
                let raw = &source[span.start..span.end];
                if raw.contains('\\') {
                    crate::lexer::decode_identifier(raw).is_ok_and(|value| value == name)
                } else {
                    raw == name
                }
            }
            TokenKind::PrivateIdent(span) => {
                let raw = &source[span.start..span.end];
                if raw.contains('\\') {
                    crate::lexer::decode_private_ident(raw)
                        .is_ok_and(|value| value == name)
                } else {
                    raw == name
                }
            }
            _ => false,
        }
    }

    pub fn description(&self, source: &str) -> String {
        match &self.kind {
            TokenKind::Eof => "end of input".into(),
            TokenKind::Ident(span) => {
                let name = crate::lexer::decode_identifier(&source[span.start..span.end])
                    .unwrap_or_else(|_| source[span.start..span.end].into());
                format!("`{name}`")
            }
            TokenKind::PrivateIdent(span) => {
                let name = crate::lexer::decode_private_ident(&source[span.start..span.end])
                    .unwrap_or_else(|_| source[span.start..span.end].into());
                format!("`#{}`", name.trim_start_matches("\0#"))
            }
            TokenKind::Number(value) => format!("number `{value}`"),
            TokenKind::BigInt(value) => format!("bigint `{value}n`"),
            TokenKind::String(_) => "string literal".into(),
            TokenKind::Template(_) => "template literal".into(),
            TokenKind::Regex { .. } => "regular expression".into(),
            TokenKind::Punct(punct) => format!("`{}`", punct.as_str()),
        }
    }
}

#[derive(Clone, Debug, thiserror::Error)]
#[error("{message} at {line}:{column}")]
pub struct LexError {
    pub message: String,
    pub line: usize,
    pub column: usize,
    pub offset: usize,
}
