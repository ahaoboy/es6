//! Data-oriented AST: nodes are stored in columnar arenas and refer to each
//! other by index, following the parser architecture described for Yuku.
//!
//! * Every expression/statement is an index into parallel kind/span vectors.
//! * Variable-length child lists live in one shared `extras` array; a list is
//!   just a `(start, len)` range into it.
//! * String values are source spans whenever possible; only decoded strings
//!   (escapes, private names, generated method names) are stored in a small
//!   side pool.
//! * Nodes are appended after their children (post-order), so speculative
//!   parsing can roll back simply by truncating every arena to a checkpoint.

pub const NO_NODE: u32 = u32::MAX;

pub type StrId = u32;
pub type ExprId = u32;
pub type StmtId = u32;
pub type PatternId = u32;
pub type FunctionId = u32;
pub type ClassId = u32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListId {
    pub start: u32,
    pub len: u32,
}

impl ListId {
    pub const EMPTY: Self = Self { start: 0, len: 0 };

    pub fn is_empty(self) -> bool {
        self.len == 0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn join(self, other: Span) -> Span {
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

/// One string entry: either a raw source span or an index into the decoded
/// string pool. Encoded in two `u32`s to keep string references compact.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StringEntry {
    pub start: u32,
    pub end: u32,
}

impl StringEntry {
    const POOL: u32 = u32::MAX;

    fn span(start: usize, end: usize) -> Self {
        debug_assert!(start <= u32::MAX as usize && end <= u32::MAX as usize);
        Self {
            start: start as u32,
            end: end as u32,
        }
    }

    fn pool(index: u32) -> Self {
        Self {
            start: Self::POOL,
            end: index,
        }
    }
}

#[derive(Clone, Copy)]
pub enum ImportSpecifier {
    Default(StrId),
    Namespace(StrId),
    Named { imported: StrId, local: StrId },
}

#[derive(Clone, Copy)]
pub struct ImportDecl {
    pub source: StrId,
    pub specifiers: ListId, // indices into `import_specifiers`
}

#[derive(Clone, Copy)]
pub struct ExportDecl {
    pub kind: ExportKind,
    /// Present for re-exports (`export { x } from "m"` / `export * from "m"`).
    pub source: Option<StrId>,
}

#[derive(Clone, Copy)]
pub enum ExportKind {
    /// `export default <expression>`
    Default(ExprId),
    /// `export var/let/const/function/class ...`
    Declaration(StmtId),
    /// `export { local as exported }`
    Named(ListId), // indices into `export_specifiers`
    /// `export * from "m"`, optionally `export * as ns from "m"`.
    All { alias: Option<StrId> },
}

#[derive(Clone, Copy)]
pub struct ExportSpecifier {
    pub local: StrId,
    pub exported: StrId,
}

#[derive(Clone, Copy)]
pub enum StmtKind {
    Empty,
    Expr(ExprId),
    Block(ListId),
    Var(VarDecl),
    Function(FunctionId),
    Class(ClassId),
    Import(ImportDecl),
    Export(ExportDecl),
    If {
        test: ExprId,
        consequent: StmtId,
        alternate: Option<StmtId>,
    },
    While {
        test: ExprId,
        body: StmtId,
    },
    DoWhile {
        body: StmtId,
        test: ExprId,
    },
    For {
        init: Option<ForInit>,
        test: Option<ExprId>,
        update: Option<ExprId>,
        body: StmtId,
    },
    ForIn {
        left: ForInit,
        right: ExprId,
        body: StmtId,
    },
    ForOf {
        left: ForInit,
        right: ExprId,
        body: StmtId,
    },
    Return(Option<ExprId>),
    Break(Option<StrId>),
    Continue(Option<StrId>),
    Throw(ExprId),
    Try {
        block: ListId,
        handler: Option<CatchClause>,
        finalizer: Option<ListId>,
    },
    Switch {
        discriminant: ExprId,
        cases: ListId, // indices into `switch_cases`
    },
    Labeled {
        label: StrId,
        body: StmtId,
    },
    Debugger,
}

#[derive(Clone, Copy)]
pub struct CatchClause {
    pub param: Option<PatternId>,
    pub body: ListId,
}

#[derive(Clone, Copy)]
pub struct SwitchCase {
    pub test: Option<ExprId>,
    pub body: ListId,
}

#[derive(Clone, Copy)]
pub enum ForInit {
    Var(VarDecl),
    Expr(ExprId),
}

#[derive(Clone, Copy)]
pub struct VarDecl {
    pub kind: VarKind,
    pub declarations: ListId, // indices into `var_declarators`
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VarKind {
    Var,
    Let,
    Const,
}

#[derive(Clone, Copy)]
pub struct VarDeclarator {
    pub pattern: PatternId,
    pub init: Option<ExprId>,
}

#[derive(Clone, Copy)]
pub enum Pattern {
    Ident(StrId),
    Array(ListId), // entries are PatternId or NO_NODE for holes
    Object(ListId), // indices into `object_pattern_properties`
    Rest(PatternId),
    Assign {
        target: PatternId,
        default: ExprId,
    },
}

#[derive(Clone, Copy)]
pub struct ObjectPatternProperty {
    pub key: PropertyName,
    pub value: PatternId,
}

#[derive(Clone, Copy)]
pub enum PropertyName {
    Ident(StrId),
    String(StrId),
    Number(f64),
    Computed(ExprId),
}

#[derive(Clone, Copy)]
pub struct Function {
    pub name: Option<StrId>,
    pub params: ListId, // PatternIds
    pub body: FunctionBody,
    pub is_arrow: bool,
    pub is_async: bool,
    pub is_generator: bool,
    pub span: Span,
}

#[derive(Clone, Copy)]
pub enum FunctionBody {
    Block(ListId),
    Expr(ExprId),
}

#[derive(Clone, Copy)]
pub struct ClassDecl {
    pub name: Option<StrId>,
    pub super_class: Option<ExprId>,
    pub elements: ListId, // indices into `class_elements`
    pub span: Span,
}

#[derive(Clone, Copy)]
pub struct ClassElement {
    pub key: PropertyName,
    pub kind: ClassElementKind,
    pub is_static: bool,
    pub function: Option<FunctionId>,
    pub value: Option<ExprId>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClassElementKind {
    Method,
    Getter,
    Setter,
    Field,
}

#[derive(Clone, Copy)]
pub enum ExprKind {
    Literal(Literal),
    Ident(StrId),
    This,
    Array(ListId),  // packed ArrayElement entries
    Object(ListId), // indices into `object_properties`
    Function(FunctionId),
    Arrow(FunctionId),
    Class(ClassId),
    Unary {
        op: UnaryOp,
        argument: ExprId,
    },
    Update {
        op: UpdateOp,
        prefix: bool,
        argument: ExprId,
    },
    Binary {
        op: BinaryOp,
        left: ExprId,
        right: ExprId,
    },
    Logical {
        op: LogicalOp,
        left: ExprId,
        right: ExprId,
    },
    Assign {
        op: AssignOp,
        target: ExprId,
        value: ExprId,
    },
    Conditional {
        test: ExprId,
        consequent: ExprId,
        alternate: ExprId,
    },
    Sequence(ListId), // ExprIds
    Member {
        object: ExprId,
        property: MemberProperty,
        optional: bool,
    },
    Call {
        callee: ExprId,
        arguments: ListId, // packed Argument entries
        optional: bool,
    },
    New {
        callee: ExprId,
        arguments: ListId,
    },
    Template {
        quasis: ListId,    // StrIds
        expressions: ListId, // ExprIds
    },
    TaggedTemplate {
        tag: ExprId,
        quasis: ListId,
        expressions: ListId,
    },
    Spread(ExprId),
    Await(ExprId),
    Yield(Option<ExprId>),
    /// `yield*` delegation (ES2022 15.5.2.6).
    YieldStar(ExprId),
}

#[derive(Clone, Copy)]
pub enum ArrayElement {
    Hole,
    Expr(ExprId),
    Spread(ExprId),
}

#[derive(Clone, Copy)]
pub enum Argument {
    Expr(ExprId),
    Spread(ExprId),
}

pub fn pack_array_element(element: ArrayElement) -> u32 {
    match element {
        ArrayElement::Hole => 0,
        ArrayElement::Expr(id) => (id << 2) | 1,
        ArrayElement::Spread(id) => (id << 2) | 2,
    }
}

pub fn unpack_array_element(raw: u32) -> ArrayElement {
    match raw & 3 {
        0 => ArrayElement::Hole,
        1 => ArrayElement::Expr(raw >> 2),
        _ => ArrayElement::Spread(raw >> 2),
    }
}

pub fn pack_argument(argument: Argument) -> u32 {
    match argument {
        Argument::Expr(id) => id << 1,
        Argument::Spread(id) => (id << 1) | 1,
    }
}

pub fn unpack_argument(raw: u32) -> Argument {
    if raw & 1 == 0 {
        Argument::Expr(raw >> 1)
    } else {
        Argument::Spread(raw >> 1)
    }
}

#[derive(Clone, Copy)]
pub enum MemberProperty {
    Ident(StrId),
    Computed(ExprId),
}

#[derive(Clone, Copy)]
pub enum ObjectProperty {
    KeyValue {
        key: PropertyName,
        value: ExprId,
    },
    Shorthand(StrId),
    Method {
        key: PropertyName,
        function: FunctionId,
        kind: MethodKind,
    },
    Spread(ExprId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MethodKind {
    Method,
    Getter,
    Setter,
}

#[derive(Clone, Copy)]
pub enum Literal {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    BigInt(StrId),
    String(StrId),
    Regex { source: StrId, flags: StrId },
}

#[derive(Clone, Copy)]
pub enum UnaryOp {
    Plus,
    Minus,
    Not,
    BitNot,
    TypeOf,
    Void,
    Delete,
}

#[derive(Clone, Copy)]
pub enum UpdateOp {
    Increment,
    Decrement,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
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
    In,
    InstanceOf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LogicalOp {
    And,
    Or,
    Nullish,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    And,
    Or,
    Nullish,
}

impl BinaryOp {
    pub fn assign_op(self) -> Option<AssignOp> {
        Some(match self {
            Self::Add => AssignOp::Add,
            Self::Sub => AssignOp::Sub,
            Self::Mul => AssignOp::Mul,
            Self::Div => AssignOp::Div,
            Self::Mod => AssignOp::Mod,
            Self::Exp => AssignOp::Exp,
            Self::BitAnd => AssignOp::BitAnd,
            Self::BitOr => AssignOp::BitOr,
            Self::BitXor => AssignOp::BitXor,
            Self::Shl => AssignOp::Shl,
            Self::Shr => AssignOp::Shr,
            Self::UShr => AssignOp::UShr,
            _ => return None,
        })
    }
}

pub struct Program {
    source: String,
    arena: AstArena,
    pub body: ListId,
}

impl Program {
    pub fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn add_static_string(&mut self, value: &str) -> StrId {
        self.arena.add_static_string(value)
    }

    pub(crate) fn push_pattern(&mut self, pattern: Pattern) -> PatternId {
        self.arena.push_pattern(pattern)
    }

    pub(crate) fn push_list(&mut self, values: &[u32]) -> ListId {
        let start = self.arena.extras.len() as u32;
        self.arena.extras.extend_from_slice(values);
        ListId {
            start,
            len: values.len() as u32,
        }
    }

    pub fn str(&self, id: StrId) -> &str {
        let entry = self.arena.strings[id as usize];
        if entry.start == u32::MAX {
            &self.arena.pool[entry.end as usize]
        } else {
            &self.source[entry.start as usize..entry.end as usize]
        }
    }

    pub fn expr_kind(&self, id: ExprId) -> ExprKind {
        self.arena.expr_kinds[id as usize]
    }

    pub fn expr_span(&self, id: ExprId) -> Span {
        self.arena.expr_spans[id as usize]
    }

    pub fn stmt_kind(&self, id: StmtId) -> StmtKind {
        self.arena.stmt_kinds[id as usize]
    }

    pub fn stmt_span(&self, id: StmtId) -> Span {
        self.arena.stmt_spans[id as usize]
    }

    pub fn pattern(&self, id: PatternId) -> Pattern {
        self.arena.patterns[id as usize]
    }

    pub fn function(&self, id: FunctionId) -> Function {
        self.arena.functions[id as usize]
    }

    pub fn class(&self, id: ClassId) -> ClassDecl {
        self.arena.classes[id as usize]
    }

    pub fn list(&self, id: ListId) -> &[u32] {
        let start = id.start as usize;
        &self.arena.extras[start..start + id.len as usize]
    }

    pub fn class_element(&self, id: u32) -> ClassElement {
        self.arena.class_elements[id as usize]
    }

    pub fn object_pattern_property(&self, id: u32) -> ObjectPatternProperty {
        self.arena.object_pattern_properties[id as usize]
    }

    pub fn var_declarator(&self, id: u32) -> VarDeclarator {
        self.arena.var_declarators[id as usize]
    }

    pub fn import_specifier(&self, id: u32) -> ImportSpecifier {
        self.arena.import_specifiers[id as usize]
    }

    pub fn export_specifier(&self, id: u32) -> ExportSpecifier {
        self.arena.export_specifiers[id as usize]
    }

    pub fn switch_case(&self, id: u32) -> SwitchCase {
        self.arena.switch_cases[id as usize]
    }

    pub fn object_property(&self, id: u32) -> ObjectProperty {
        self.arena.object_properties[id as usize]
    }

    pub fn array_element(&self, raw: u32) -> ArrayElement {
        unpack_array_element(raw)
    }

    pub fn argument(&self, raw: u32) -> Argument {
        unpack_argument(raw)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AstCheckpoint {
    pool: usize,
    strings: usize,
    extras: usize,
    expr_kinds: usize,
    expr_spans: usize,
    stmt_kinds: usize,
    stmt_spans: usize,
    patterns: usize,
    functions: usize,
    classes: usize,
    class_elements: usize,
    object_pattern_properties: usize,
    var_declarators: usize,
    import_specifiers: usize,
    export_specifiers: usize,
    switch_cases: usize,
    object_properties: usize,
}

#[derive(Default)]
pub(crate) struct AstArena {
    pub pool: Vec<String>,
    pub strings: Vec<StringEntry>,
    pub extras: Vec<u32>,
    pub expr_kinds: Vec<ExprKind>,
    pub expr_spans: Vec<Span>,
    pub stmt_kinds: Vec<StmtKind>,
    pub stmt_spans: Vec<Span>,
    pub patterns: Vec<Pattern>,
    pub functions: Vec<Function>,
    pub classes: Vec<ClassDecl>,
    pub class_elements: Vec<ClassElement>,
    pub object_pattern_properties: Vec<ObjectPatternProperty>,
    pub var_declarators: Vec<VarDeclarator>,
    pub import_specifiers: Vec<ImportSpecifier>,
    pub export_specifiers: Vec<ExportSpecifier>,
    pub switch_cases: Vec<SwitchCase>,
    pub object_properties: Vec<ObjectProperty>,
}

impl AstArena {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_span_string(&mut self, start: usize, end: usize) -> StrId {
        let id = self.strings.len() as StrId;
        self.strings.push(StringEntry::span(start, end));
        id
    }

    pub fn add_pooled_string(&mut self, value: String) -> StrId {
        let index = self.pool.len() as u32;
        self.pool.push(value);
        let id = self.strings.len() as StrId;
        self.strings.push(StringEntry::pool(index));
        id
    }

    pub fn add_static_string(&mut self, value: &str) -> StrId {
        self.add_pooled_string(value.to_owned())
    }

    pub fn push_expr(&mut self, kind: ExprKind, span: Span) -> ExprId {
        let id = self.expr_kinds.len() as ExprId;
        self.expr_kinds.push(kind);
        self.expr_spans.push(span);
        id
    }

    pub fn push_stmt(&mut self, kind: StmtKind, span: Span) -> StmtId {
        let id = self.stmt_kinds.len() as StmtId;
        self.stmt_kinds.push(kind);
        self.stmt_spans.push(span);
        id
    }

    pub fn push_pattern(&mut self, pattern: Pattern) -> PatternId {
        let id = self.patterns.len() as PatternId;
        self.patterns.push(pattern);
        id
    }

    pub fn push_function(&mut self, function: Function) -> FunctionId {
        let id = self.functions.len() as FunctionId;
        self.functions.push(function);
        id
    }

    pub fn push_class(&mut self, class: ClassDecl) -> ClassId {
        let id = self.classes.len() as ClassId;
        self.classes.push(class);
        id
    }

    pub fn finish_list(&mut self, scratch: &mut Vec<u32>, base: usize) -> ListId {
        let len = scratch.len() - base;
        let start = self.extras.len() as u32;
        self.extras.extend_from_slice(&scratch[base..]);
        scratch.truncate(base);
        ListId {
            start,
            len: len as u32,
        }
    }

    pub fn checkpoint(&self) -> AstCheckpoint {
        AstCheckpoint {
            pool: self.pool.len(),
            strings: self.strings.len(),
            extras: self.extras.len(),
            expr_kinds: self.expr_kinds.len(),
            expr_spans: self.expr_spans.len(),
            stmt_kinds: self.stmt_kinds.len(),
            stmt_spans: self.stmt_spans.len(),
            patterns: self.patterns.len(),
            functions: self.functions.len(),
            classes: self.classes.len(),
            class_elements: self.class_elements.len(),
            object_pattern_properties: self.object_pattern_properties.len(),
            var_declarators: self.var_declarators.len(),
            import_specifiers: self.import_specifiers.len(),
            export_specifiers: self.export_specifiers.len(),
            switch_cases: self.switch_cases.len(),
            object_properties: self.object_properties.len(),
        }
    }

    pub fn rollback(&mut self, checkpoint: AstCheckpoint) {
        self.pool.truncate(checkpoint.pool);
        self.strings.truncate(checkpoint.strings);
        self.extras.truncate(checkpoint.extras);
        self.expr_kinds.truncate(checkpoint.expr_kinds);
        self.expr_spans.truncate(checkpoint.expr_spans);
        self.stmt_kinds.truncate(checkpoint.stmt_kinds);
        self.stmt_spans.truncate(checkpoint.stmt_spans);
        self.patterns.truncate(checkpoint.patterns);
        self.functions.truncate(checkpoint.functions);
        self.classes.truncate(checkpoint.classes);
        self.class_elements.truncate(checkpoint.class_elements);
        self.object_pattern_properties
            .truncate(checkpoint.object_pattern_properties);
        self.var_declarators.truncate(checkpoint.var_declarators);
        self.import_specifiers
            .truncate(checkpoint.import_specifiers);
        self.export_specifiers
            .truncate(checkpoint.export_specifiers);
        self.switch_cases.truncate(checkpoint.switch_cases);
        self.object_properties.truncate(checkpoint.object_properties);
    }
}

pub(crate) fn finish_program(source: &str, arena: AstArena, body: ListId) -> Program {
    Program {
        source: source.to_owned(),
        arena,
        body,
    }
}
