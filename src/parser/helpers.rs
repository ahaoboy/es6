//! Parser helpers: operator tables.

use super::*;

#[derive(PartialEq, Clone, Copy)]
pub(super) enum BinaryKind {
    Binary(BinaryOp),
    Logical(LogicalOp),
}

pub(super) fn assign_operator(punct: Punct) -> Option<AssignOp> {
    Some(match punct {
        Punct::Assign => AssignOp::Assign,
        Punct::AddAssign => AssignOp::Add,
        Punct::SubAssign => AssignOp::Sub,
        Punct::MulAssign => AssignOp::Mul,
        Punct::DivAssign => AssignOp::Div,
        Punct::ModAssign => AssignOp::Mod,
        Punct::ExpAssign => AssignOp::Exp,
        Punct::BitAndAssign => AssignOp::BitAnd,
        Punct::BitOrAssign => AssignOp::BitOr,
        Punct::BitXorAssign => AssignOp::BitXor,
        Punct::ShlAssign => AssignOp::Shl,
        Punct::ShrAssign => AssignOp::Shr,
        Punct::UShrAssign => AssignOp::UShr,
        Punct::AndAssign => AssignOp::And,
        Punct::OrAssign => AssignOp::Or,
        Punct::NullishAssign => AssignOp::Nullish,
        _ => return None,
    })
}

pub(super) fn binary_operator(token: &Token, source: &str) -> Option<(u8, BinaryKind)> {
    let result = match &token.kind {
        TokenKind::Punct(punct) => match punct {
            Punct::Nullish => (1, BinaryKind::Logical(LogicalOp::Nullish)),
            Punct::Or => (2, BinaryKind::Logical(LogicalOp::Or)),
            Punct::And => (3, BinaryKind::Logical(LogicalOp::And)),
            Punct::BitOr => (4, BinaryKind::Binary(BinaryOp::BitOr)),
            Punct::BitXor => (5, BinaryKind::Binary(BinaryOp::BitXor)),
            Punct::BitAnd => (6, BinaryKind::Binary(BinaryOp::BitAnd)),
            Punct::Eq => (7, BinaryKind::Binary(BinaryOp::Eq)),
            Punct::Ne => (7, BinaryKind::Binary(BinaryOp::Ne)),
            Punct::StrictEq => (7, BinaryKind::Binary(BinaryOp::StrictEq)),
            Punct::StrictNe => (7, BinaryKind::Binary(BinaryOp::StrictNe)),
            Punct::Lt => (8, BinaryKind::Binary(BinaryOp::Lt)),
            Punct::Le => (8, BinaryKind::Binary(BinaryOp::Le)),
            Punct::Gt => (8, BinaryKind::Binary(BinaryOp::Gt)),
            Punct::Ge => (8, BinaryKind::Binary(BinaryOp::Ge)),
            Punct::Shl => (9, BinaryKind::Binary(BinaryOp::Shl)),
            Punct::Shr => (9, BinaryKind::Binary(BinaryOp::Shr)),
            Punct::UShr => (9, BinaryKind::Binary(BinaryOp::UShr)),
            Punct::Plus => (10, BinaryKind::Binary(BinaryOp::Add)),
            Punct::Minus => (10, BinaryKind::Binary(BinaryOp::Sub)),
            Punct::Star => (11, BinaryKind::Binary(BinaryOp::Mul)),
            Punct::Slash => (11, BinaryKind::Binary(BinaryOp::Div)),
            Punct::Percent => (11, BinaryKind::Binary(BinaryOp::Mod)),
            Punct::Exp => (12, BinaryKind::Binary(BinaryOp::Exp)),
            _ => return None,
        },
        TokenKind::Ident(span) => {
            let raw = &source[span.start..span.end];
            let decoded;
            let name = if raw.contains('\\') {
                decoded = decode_identifier(raw).ok()?;
                decoded.as_str()
            } else {
                raw
            };
            match name {
                "in" => (8, BinaryKind::Binary(BinaryOp::In)),
                "instanceof" => (8, BinaryKind::Binary(BinaryOp::InstanceOf)),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(result)
}
