//! Byte-oriented scanner, the counterpart of QuickJS `next_token`
//! (quickjs.c:23099) with string/template/regexp readers corresponding to
//! `js_parse_string` (22729), `js_parse_template_part` (22660) and
//! `js_parse_regexp` (22873).
//!
//! The scanner keeps string-like token values as source spans. It validates
//! escapes but only allocates when the parser asks for a decoded value.

mod token;

pub use token::*;

use crate::ast::Span;

#[derive(Clone, Copy)]
pub struct Lexer<'a> {
    source: &'a str,
    bytes: &'a [u8],
    pos: usize,
    end: usize,
    line: usize,
    column: usize,
}

impl<'a> Lexer<'a> {
    pub fn new(source: &'a str) -> Self {
        Self {
            source,
            bytes: source.as_bytes(),
            pos: 0,
            end: source.len(),
            line: 1,
            column: 1,
        }
    }

    /// Create a scanner restricted to `source[start..end]`. Used for template
    /// expression fragments while keeping absolute source offsets and the
    /// line/column at the start of the expression.
    pub(crate) fn with_range(
        source: &'a str,
        start: usize,
        end: usize,
        line: usize,
        column: usize,
    ) -> Self {
        Self {
            source,
            bytes: source.as_bytes(),
            pos: start,
            end,
            line,
            column,
        }
    }

    pub fn offset(&self) -> usize {
        self.pos
    }

    pub fn next_token(&mut self) -> Result<Token, LexError> {
        self.skip_whitespace_and_comments()?;
        let start = self.pos;
        let line = self.line;
        let column = self.column;
        let Some(first) = self.peek_byte(0) else {
            return Ok(Token {
                kind: TokenKind::Eof,
                start,
                end: start,
                line,
                column,
            });
        };
        let ch = if first < 0x80 {
            first as char
        } else {
            self.peek().expect("non-ascii byte")
        };
        let kind = match first {
            b'"' | b'\'' => TokenKind::String(self.read_string(ch)?),
            b'`' => TokenKind::Template(std::rc::Rc::new(self.read_template()?)),
            b'0'..=b'9' => self.read_number_token()?,
            b'.' if self.peek_byte(1).is_some_and(|b| b.is_ascii_digit()) => {
                self.read_number_token()?
            }
            b'#' if self.peek_n(1).is_some_and(is_ident_start) => {
                self.bump();
                self.read_identifier()?;
                TokenKind::PrivateIdent(Span {
                    start,
                    end: self.pos,
                })
            }
            _ if is_ident_start(ch) || ch == '\\' => {
                self.read_identifier()?;
                TokenKind::Ident(Span {
                    start,
                    end: self.pos,
                })
            }
            _ => TokenKind::Punct(self.read_punct()?),
        };
        Ok(Token {
            kind,
            start,
            end: self.pos,
            line,
            column,
        })
    }

    /// Re-scans the current `/` token as a regular expression. The parser uses
    /// this when a slash appears in prefix position. `line`/`column` are those
    /// of the slash token, so no prefix rescan is needed.
    pub fn rescan_regex(
        &mut self,
        start: usize,
        line: usize,
        column: usize,
    ) -> Result<TokenKind, LexError> {
        self.pos = start;
        self.line = line;
        self.column = column;
        self.bump();
        let source_start = self.pos;
        let mut in_class = false;
        let mut escaped = false;
        loop {
            let Some(ch) = self.peek() else {
                return Err(self.error("Unterminated regular expression"));
            };
            if ch == '\n' {
                return Err(self.error("Unterminated regular expression"));
            }
            if escaped {
                self.bump();
                escaped = false;
                continue;
            }
            match ch {
                '\\' => {
                    self.bump();
                    escaped = true;
                }
                '[' => {
                    in_class = true;
                    self.bump();
                }
                ']' => {
                    in_class = false;
                    self.bump();
                }
                '/' if !in_class => {
                    let source_end = self.pos;
                    self.bump();
                    let flags_start = self.pos;
                    while let Some(ch) = self.peek() {
                        if is_ident_continue(ch) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    return Ok(TokenKind::Regex {
                        source: Span {
                            start: source_start,
                            end: source_end,
                        },
                        flags: Span {
                            start: flags_start,
                            end: self.pos,
                        },
                    });
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    #[inline]
    fn peek(&self) -> Option<char> {
        if self.pos >= self.end {
            return None;
        }
        let b = self.bytes[self.pos];
        if b < 0x80 {
            return Some(b as char);
        }
        self.source[self.pos..self.end].chars().next()
    }

    #[inline]
    fn peek_byte(&self, n: usize) -> Option<u8> {
        let pos = self.pos + n;
        if pos >= self.end {
            return None;
        }
        Some(self.bytes[pos])
    }

    #[inline]
    fn peek_n(&self, n: usize) -> Option<char> {
        let pos = self.pos + n;
        if pos >= self.end {
            return None;
        }
        let b = self.bytes[pos];
        if b < 0x80 {
            return Some(b as char);
        }
        self.source[self.pos..self.end].chars().nth(n)
    }

    #[inline]
    fn bump(&mut self) -> Option<char> {
        if self.pos >= self.end {
            return None;
        }
        let b = self.bytes[self.pos];
        let ch = if b < 0x80 {
            self.pos += 1;
            b as char
        } else {
            let ch = self.source[self.pos..self.end].chars().next()?;
            self.pos += ch.len_utf8();
            ch
        };
        if ch == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(ch)
    }

    fn error(&self, message: impl Into<String>) -> LexError {
        LexError {
            message: message.into(),
            line: self.line,
            column: self.column,
            offset: self.pos,
        }
    }

    fn skip_whitespace_and_comments(&mut self) -> Result<(), LexError> {
        loop {
            // ASCII fast path for the whitespace that makes up nearly all
            // separators; other Unicode whitespace goes through `char`.
            while let Some(b) = self.peek_byte(0) {
                match b {
                    b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c => {
                        self.bump();
                    }
                    0x80..=0xff if self.peek().is_some_and(char::is_whitespace) => {
                        self.bump();
                    }
                    _ => break,
                }
            }
            if self.peek_byte(0) == Some(b'/') && self.peek_byte(1) == Some(b'/') {
                while let Some(ch) = self.bump() {
                    if ch == '\n' {
                        break;
                    }
                }
                continue;
            }
            if self.peek_byte(0) == Some(b'/') && self.peek_byte(1) == Some(b'*') {
                self.bump();
                self.bump();
                let mut closed = false;
                while self.peek().is_some() {
                    if self.peek_byte(0) == Some(b'*') && self.peek_byte(1) == Some(b'/') {
                        self.bump();
                        self.bump();
                        closed = true;
                        break;
                    }
                    self.bump();
                }
                if !closed {
                    return Err(self.error("Unterminated comment"));
                }
                continue;
            }
            return Ok(());
        }
    }

    fn read_identifier(&mut self) -> Result<(), LexError> {
        // ASCII identifiers are the overwhelmingly common case: scan them
        // with a byte loop and keep the table lookups for non-ASCII input.
        loop {
            let Some(b) = self.peek_byte(0) else {
                return Ok(());
            };
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'$' {
                self.pos += 1;
                self.column += 1;
                continue;
            }
            if b < 0x80 {
                break;
            }
            let ch = self.peek().expect("non-ascii byte");
            if is_ident_continue(ch) {
                self.bump();
                continue;
            }
            break;
        }
        // The leading character was validated by the caller, so every
        // remaining character is a continuation.
        let mut first = false;
        while let Some(ch) = self.peek() {
            if ch == '\\' {
                self.bump();
                if self.peek() != Some('u') {
                    return Err(self.error("Invalid identifier escape"));
                }
                self.bump();
                let value = if self.peek() == Some('{') {
                    self.bump();
                    let mut hex = String::new();
                    while let Some(ch) = self.peek() {
                        if ch == '}' {
                            break;
                        }
                        hex.push(ch);
                        self.bump();
                    }
                    if self.peek() != Some('}') {
                        return Err(self.error("Unterminated unicode escape"));
                    }
                    self.bump();
                    u32::from_str_radix(&hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .ok_or_else(|| self.error("Invalid unicode escape"))?
                } else {
                    let hex = self.read_hex(4)?;
                    char::from_u32(hex).ok_or_else(|| self.error("Invalid unicode escape"))?
                };
                if (first && !is_ident_start(value)) || (!first && !is_ident_continue(value)) {
                    return Err(self.error("Invalid identifier escape"));
                }
            } else if (first && is_ident_start(ch)) || (!first && is_ident_continue(ch)) {
                self.bump();
            } else {
                break;
            }
            first = false;
        }
        Ok(())
    }

    fn read_number_token(&mut self) -> Result<TokenKind, LexError> {
        let start = self.pos;
        if self.peek() == Some('0') {
            let radix = match self.peek_n(1) {
                Some('x' | 'X') => Some(16),
                Some('b' | 'B') => Some(2),
                Some('o' | 'O') => Some(8),
                _ => None,
            };
            if let Some(radix) = radix {
                self.bump();
                self.bump();
                while let Some(ch) = self.peek() {
                    if ch.is_digit(radix) || ch == '_' {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let raw = &self.source[start + 2..self.pos];
                if raw.is_empty() || raw.starts_with('_') || raw.ends_with('_') {
                    return Err(self.error("Invalid number literal"));
                }
                let digits = raw.replace('_', "");
                if self.peek() == Some('n') {
                    self.bump();
                    return Ok(TokenKind::BigInt(format!(
                        "{}{}",
                        &self.source[start..start + 2],
                        digits
                    )));
                }
                let value = u64::from_str_radix(&digits, radix)
                    .map(|value| value as f64)
                    .map_err(|_| self.error("Invalid number literal"))?;
                return Ok(TokenKind::Number(value));
            }
        }
        let mut has_fraction_or_exponent = false;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_digit() || ch == '_' {
                self.bump();
            } else {
                break;
            }
        }
        if self.peek() == Some('.') {
            has_fraction_or_exponent = true;
            self.bump();
            while let Some(ch) = self.peek() {
                if ch.is_ascii_digit() || ch == '_' {
                    self.bump();
                } else {
                    break;
                }
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            has_fraction_or_exponent = true;
            self.bump();
            if matches!(self.peek(), Some('+' | '-')) {
                self.bump();
            }
            let mut digits = 0;
            while let Some(ch) = self.peek() {
                if ch.is_ascii_digit() || ch == '_' {
                    self.bump();
                    digits += 1;
                } else {
                    break;
                }
            }
            if digits == 0 {
                return Err(self.error("Invalid number"));
            }
        }
        if !has_fraction_or_exponent && self.peek() == Some('n') {
            self.bump();
            let raw = &self.source[start..self.pos - 1];
            let digits = raw.replace('_', "");
            if digits.is_empty()
                || raw.starts_with('_')
                || raw.ends_with('_')
                || (digits.len() > 1 && digits.starts_with('0'))
            {
                return Err(self.error("Invalid BigInt literal"));
            }
            return Ok(TokenKind::BigInt(digits));
        }
        let raw = &self.source[start..self.pos];
        let value = if raw.contains('_') {
            raw.replace('_', "")
                .parse()
                .map_err(|_| self.error("Invalid number literal"))?
        } else {
            raw.parse()
                .map_err(|_| self.error("Invalid number literal"))?
        };
        Ok(TokenKind::Number(value))
    }

    fn read_hex(&mut self, count: usize) -> Result<u32, LexError> {
        let mut value = 0;
        for _ in 0..count {
            let Some(ch) = self.peek() else {
                return Err(self.error("Invalid hexadecimal escape"));
            };
            let digit = ch
                .to_digit(16)
                .ok_or_else(|| self.error("Invalid hexadecimal escape"))?;
            value = value * 16 + digit;
            self.bump();
        }
        Ok(value)
    }

    fn read_string(&mut self, quote: char) -> Result<Span, LexError> {
        self.bump();
        let start = self.pos;
        loop {
            let Some(ch) = self.peek() else {
                return Err(self.error("Unterminated string"));
            };
            if ch == quote {
                let end = self.pos;
                self.bump();
                return Ok(Span { start, end });
            }
            if ch == '\n' {
                self.bump();
                return Err(self.error("Unterminated string"));
            }
            if ch == '\\' {
                self.bump();
                self.skip_escape()?;
            } else {
                self.bump();
            }
        }
    }

    /// Validate and skip one escape sequence after the backslash was read.
    fn skip_escape(&mut self) -> Result<(), LexError> {
        let Some(ch) = self.bump() else {
            return Err(self.error("Invalid escape sequence"));
        };
        match ch {
            'n' | 'r' | 't' | 'b' | 'f' | 'v' | '0' | '\n' => {}
            '\r' => {
                if self.peek() == Some('\n') {
                    self.bump();
                }
            }
            'x' => {
                self.read_hex(2)?;
            }
            'u' => {
                if self.peek() == Some('{') {
                    self.bump();
                    let mut hex = String::new();
                    while let Some(ch) = self.peek() {
                        if ch == '}' {
                            break;
                        }
                        hex.push(ch);
                        self.bump();
                    }
                    if self.peek() != Some('}') {
                        return Err(self.error("Unterminated unicode escape"));
                    }
                    self.bump();
                    u32::from_str_radix(&hex, 16)
                        .map_err(|_| self.error("Invalid unicode escape"))?;
                } else {
                    self.read_hex(4)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn read_template(&mut self) -> Result<TemplateToken, LexError> {
        self.bump();
        let mut quasis = Vec::new();
        let mut expressions = Vec::new();
        let mut chunk_start = self.pos;
        loop {
            let Some(ch) = self.peek() else {
                return Err(self.error("Unterminated template literal"));
            };
            match ch {
                '`' => {
                    let end = self.pos;
                    self.bump();
                    quasis.push(Span {
                        start: chunk_start,
                        end,
                    });
                    break;
                }
                '$' if self.peek_n(1) == Some('{') => {
                    let end = self.pos;
                    self.bump();
                    self.bump();
                    quasis.push(Span {
                        start: chunk_start,
                        end,
                    });
                    let expr_start = self.pos;
                    let expr_line = self.line;
                    let expr_column = self.column;
                    self.skip_template_expression()?;
                    let expr_end = self.pos.saturating_sub(1);
                    expressions.push(TemplateExpression {
                        span: Span {
                            start: expr_start,
                            end: expr_end,
                        },
                        line: expr_line,
                        column: expr_column,
                    });
                    chunk_start = self.pos;
                }
                '\\' => {
                    self.bump();
                    self.skip_escape()?;
                }
                '\r' => {
                    self.bump();
                    if self.peek() == Some('\n') {
                        self.bump();
                    }
                }
                _ => {
                    self.bump();
                }
            }
        }
        Ok(TemplateToken {
            quasis,
            expressions,
        })
    }

    fn skip_template_expression(&mut self) -> Result<(), LexError> {
        let mut depth = 1usize;
        while depth > 0 {
            let Some(ch) = self.bump() else {
                return Err(self.error("Unterminated template expression"));
            };
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                '\'' | '"' => self.skip_quoted(ch)?,
                '`' => self.skip_nested_template()?,
                '/' if self.peek() == Some('/') => {
                    while let Some(ch) = self.bump() {
                        if ch == '\n' {
                            break;
                        }
                    }
                }
                '/' if self.peek() == Some('*') => {
                    self.bump();
                    let mut closed = false;
                    while let Some(ch) = self.bump() {
                        if ch == '*' && self.peek() == Some('/') {
                            self.bump();
                            closed = true;
                            break;
                        }
                    }
                    if !closed {
                        return Err(self.error("Unterminated comment"));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn skip_quoted(&mut self, quote: char) -> Result<(), LexError> {
        loop {
            let Some(ch) = self.bump() else {
                return Err(self.error("Unterminated string"));
            };
            if ch == '\\' {
                self.bump();
            } else if ch == quote {
                return Ok(());
            }
        }
    }

    fn skip_nested_template(&mut self) -> Result<(), LexError> {
        loop {
            let Some(ch) = self.bump() else {
                return Err(self.error("Unterminated template literal"));
            };
            match ch {
                '\\' => {
                    self.bump();
                }
                '`' => return Ok(()),
                '$' if self.peek() == Some('{') => {
                    self.bump();
                    self.skip_template_expression()?;
                }
                _ => {}
            }
        }
    }

    fn read_punct(&mut self) -> Result<Punct, LexError> {
        use Punct::*;
        let first = self.peek_byte(0).ok_or_else(|| self.error("Unexpected end of input"))?;
        let second = self.peek_byte(1).unwrap_or(0);
        let third = self.peek_byte(2).unwrap_or(0);
        // Longest match first, dispatched on the leading byte.
        let (punct, width) = match first {
            b'>' => {
                if second == b'>' && third == b'>' {
                    if self.peek_byte(3) == Some(b'=') {
                        (UShrAssign, 4)
                    } else {
                        (UShr, 3)
                    }
                } else if second == b'>' && third == b'=' {
                    (ShrAssign, 3)
                } else if second == b'>' {
                    (Shr, 2)
                } else if second == b'=' {
                    (Ge, 2)
                } else {
                    (Gt, 1)
                }
            }
            b'=' => match (second, third) {
                (b'=', b'=') => (StrictEq, 3),
                (b'=', _) => (Eq, 2),
                (b'>', _) => (Arrow, 2),
                _ => (Assign, 1),
            },
            b'!' => match (second, third) {
                (b'=', b'=') => (StrictNe, 3),
                (b'=', _) => (Ne, 2),
                _ => (Not, 1),
            },
            b'<' => match second {
                b'<' => {
                    if third == b'=' {
                        (ShlAssign, 3)
                    } else {
                        (Shl, 2)
                    }
                }
                b'=' => (Le, 2),
                _ => (Lt, 1),
            },
            b'&' => match second {
                b'&' => {
                    if third == b'=' {
                        (AndAssign, 3)
                    } else {
                        (And, 2)
                    }
                }
                b'=' => (BitAndAssign, 2),
                _ => (BitAnd, 1),
            },
            b'|' => match second {
                b'|' => {
                    if third == b'=' {
                        (OrAssign, 3)
                    } else {
                        (Or, 2)
                    }
                }
                b'=' => (BitOrAssign, 2),
                _ => (BitOr, 1),
            },
            b'^' => {
                if second == b'=' {
                    (BitXorAssign, 2)
                } else {
                    (BitXor, 1)
                }
            }
            b'?' => match second {
                b'?' => {
                    if third == b'=' {
                        (NullishAssign, 3)
                    } else {
                        (Nullish, 2)
                    }
                }
                b'.' => (QuestionDot, 2),
                _ => (Question, 1),
            },
            b'.' => {
                if second == b'.' && third == b'.' {
                    (Ellipsis, 3)
                } else {
                    (Dot, 1)
                }
            }
            b'*' => {
                if second == b'*' {
                    if third == b'=' {
                        (ExpAssign, 3)
                    } else {
                        (Exp, 2)
                    }
                } else if second == b'=' {
                    (MulAssign, 2)
                } else {
                    (Star, 1)
                }
            }
            b'+' => {
                if second == b'+' {
                    (Inc, 2)
                } else if second == b'=' {
                    (AddAssign, 2)
                } else {
                    (Plus, 1)
                }
            }
            b'-' => {
                if second == b'-' {
                    (Dec, 2)
                } else if second == b'=' {
                    (SubAssign, 2)
                } else {
                    (Minus, 1)
                }
            }
            b'/' => {
                if second == b'=' {
                    (DivAssign, 2)
                } else {
                    (Slash, 1)
                }
            }
            b'%' => {
                if second == b'=' {
                    (ModAssign, 2)
                } else {
                    (Percent, 1)
                }
            }
            b'~' => (BitNot, 1),
            b'{' => (LBrace, 1),
            b'}' => (RBrace, 1),
            b'(' => (LParen, 1),
            b')' => (RParen, 1),
            b'[' => (LBracket, 1),
            b']' => (RBracket, 1),
            b';' => (Semicolon, 1),
            b',' => (Comma, 1),
            b':' => (Colon, 1),
            _ => {
                let ch = &self.source[self.pos..self.end].chars().next().unwrap_or('?');
                return Err(self.error(format!("Unexpected character `{ch}`")));
            }
        };
        for _ in 0..width {
            self.bump();
        }
        Ok(punct)
    }
}

fn is_ident_start(ch: char) -> bool {
    ch == '$' || ch == '_' || unicode_ident::is_xid_start(ch)
}

fn is_ident_continue(ch: char) -> bool {
    ch == '$'
        || ch == '_'
        || ch == '\u{200C}'
        || ch == '\u{200D}'
        || unicode_ident::is_xid_continue(ch)
}

fn decode_error(message: &str) -> LexError {
    LexError {
        message: message.into(),
        line: 0,
        column: 0,
        offset: 0,
    }
}

fn decode_escape(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    result: &mut String,
) -> Result<(), LexError> {
    let Some(ch) = chars.next() else {
        return Err(decode_error("Invalid escape sequence"));
    };
    match ch {
        'n' => result.push('\n'),
        'r' => result.push('\r'),
        't' => result.push('\t'),
        'b' => result.push('\u{0008}'),
        'f' => result.push('\u{000C}'),
        'v' => result.push('\u{000B}'),
        '0' => result.push('\0'),
        '\n' => {}
        '\r' => {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
        }
        'x' => {
            let value = read_hex_chars(chars, 2)?;
            result.push(char::from_u32(value).unwrap_or('\u{FFFD}'));
        }
        'u' => {
            let value = if chars.peek() == Some(&'{') {
                chars.next();
                let mut hex = String::new();
                while let Some(&ch) = chars.peek() {
                    if ch == '}' {
                        break;
                    }
                    hex.push(ch);
                    chars.next();
                }
                if chars.next() != Some('}') {
                    return Err(decode_error("Unterminated unicode escape"));
                }
                u32::from_str_radix(&hex, 16).map_err(|_| decode_error("Invalid unicode escape"))?
            } else {
                read_hex_chars(chars, 4)?
            };
            result.push(char::from_u32(value).unwrap_or('\u{FFFD}'));
        }
        other => result.push(other),
    }
    Ok(())
}

fn read_hex_chars(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    count: usize,
) -> Result<u32, LexError> {
    let mut value = 0;
    for _ in 0..count {
        let Some(ch) = chars.next() else {
            return Err(decode_error("Invalid hexadecimal escape"));
        };
        let digit = ch
            .to_digit(16)
            .ok_or_else(|| decode_error("Invalid hexadecimal escape"))?;
        value = value * 16 + digit;
    }
    Ok(value)
}

pub(crate) fn decode_identifier(raw: &str) -> Result<String, LexError> {
    let mut result = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    let mut first = true;
    while let Some(ch) = chars.next() {
        let value = if ch == '\\' {
            if chars.next() != Some('u') {
                return Err(decode_error("Invalid identifier escape"));
            }
            let value = if chars.peek() == Some(&'{') {
                chars.next();
                let mut hex = String::new();
                while let Some(&ch) = chars.peek() {
                    if ch == '}' {
                        break;
                    }
                    hex.push(ch);
                    chars.next();
                }
                if chars.next() != Some('}') {
                    return Err(decode_error("Unterminated unicode escape"));
                }
                u32::from_str_radix(&hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or_else(|| decode_error("Invalid unicode escape"))?
            } else {
                let hex = read_hex_chars(&mut chars, 4)?;
                char::from_u32(hex).ok_or_else(|| decode_error("Invalid unicode escape"))?
            };
            if (first && !is_ident_start(value)) || (!first && !is_ident_continue(value)) {
                return Err(decode_error("Invalid identifier escape"));
            }
            value
        } else {
            ch
        };
        result.push(value);
        first = false;
    }
    Ok(result)
}

pub(crate) fn decode_private_ident(raw: &str) -> Result<String, LexError> {
    let raw = raw.strip_prefix('#').unwrap_or(raw);
    let decoded = decode_identifier(raw)?;
    Ok(format!("\0#{decoded}"))
}

pub(crate) fn decode_string(raw: &str) -> Result<String, LexError> {
    let mut result = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            decode_escape(&mut chars, &mut result)?;
        } else {
            result.push(ch);
        }
    }
    Ok(result)
}

pub(crate) fn decode_template_quasi(raw: &str) -> Result<String, LexError> {
    let mut result = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => decode_escape(&mut chars, &mut result)?,
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                result.push('\n');
            }
            _ => result.push(ch),
        }
    }
    Ok(result)
}
