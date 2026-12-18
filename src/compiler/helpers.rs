//! Free helper functions: name collection, arguments usage analysis,
//! static-key extraction and operator tables. All traversals work on the
//! indexed arena (`Program`) instead of pointer trees.

use std::collections::HashSet;

use super::*;

pub(super) fn pattern_names(ast: &Program, pattern: PatternId) -> Vec<String> {
    let mut names = Vec::new();
    collect_pattern_names(ast, pattern, &mut names);
    names
}

pub(super) fn collect_pattern_names(ast: &Program, pattern: PatternId, names: &mut Vec<String>) {
    match ast.pattern(pattern) {
        Pattern::Ident(name) => names.push(ast.str(name).to_owned()),
        Pattern::Assign { target, .. } => collect_pattern_names(ast, target, names),
        Pattern::Array(elements) => {
            for element in ast.list(elements) {
                if *element != NO_NODE {
                    collect_pattern_names(ast, *element, names);
                }
            }
        }
        Pattern::Object(properties) => {
            for property in ast.list(properties) {
                collect_pattern_names(ast, ast.object_pattern_property(*property).value, names);
            }
        }
        Pattern::Rest(inner) => collect_pattern_names(ast, inner, names),
    }
}

pub(super) fn collect_var_names(ast: &Program, statements: ListId) -> Vec<String> {
    let mut names = Vec::new();
    collect_var_names_list(ast, statements, &mut names);
    names
}

fn collect_var_names_list(ast: &Program, statements: ListId, names: &mut Vec<String>) {
    for statement in ast.list(statements) {
        collect_var_names_stmt(ast, *statement, names);
    }
}

fn collect_var_names_stmt(ast: &Program, statement: StmtId, names: &mut Vec<String>) {
    match ast.stmt_kind(statement) {
        StmtKind::Export(export) => {
            if let ExportKind::Declaration(declaration) = export.kind {
                collect_var_names_stmt(ast, declaration, names);
            }
        }
        StmtKind::Var(declaration) => {
            if declaration.kind == VarKind::Var {
                for declarator in ast.list(declaration.declarations) {
                    collect_pattern_names(ast, ast.var_declarator(*declarator).pattern, names);
                }
            }
        }
        StmtKind::Function(function) => {
            if let Some(name) = ast.function(function).name {
                names.push(ast.str(name).to_owned());
            }
        }
        StmtKind::Block(body) => collect_var_names_list(ast, body, names),
        StmtKind::If {
            consequent,
            alternate,
            ..
        } => {
            collect_var_names_stmt(ast, consequent, names);
            if let Some(alternate) = alternate {
                collect_var_names_stmt(ast, alternate, names);
            }
        }
        StmtKind::While { body, .. } | StmtKind::DoWhile { body, .. } | StmtKind::Labeled { body, .. } => {
            collect_var_names_stmt(ast, body, names)
        }
        StmtKind::For { init, body, .. } => {
            if let Some(ForInit::Var(declaration)) = init
                && declaration.kind == VarKind::Var
            {
                for declarator in ast.list(declaration.declarations) {
                    collect_pattern_names(ast, ast.var_declarator(*declarator).pattern, names);
                }
            }
            collect_var_names_stmt(ast, body, names);
        }
        StmtKind::ForIn { left, body, .. } | StmtKind::ForOf { left, body, .. } => {
            if let ForInit::Var(declaration) = left
                && declaration.kind == VarKind::Var
            {
                for declarator in ast.list(declaration.declarations) {
                    collect_pattern_names(ast, ast.var_declarator(*declarator).pattern, names);
                }
            }
            collect_var_names_stmt(ast, body, names);
        }
        StmtKind::Try {
            block,
            handler,
            finalizer,
        } => {
            collect_var_names_list(ast, block, names);
            if let Some(handler) = handler {
                collect_var_names_list(ast, handler.body, names);
            }
            if let Some(finalizer) = finalizer {
                collect_var_names_list(ast, finalizer, names);
            }
        }
        StmtKind::Switch { cases, .. } => {
            for case in ast.list(cases) {
                collect_var_names_list(ast, ast.switch_case(*case).body, names);
            }
        }
        _ => {}
    }
}

/// Bindings introduced by a declaration, used to populate the exports
/// namespace of an `export <declaration>` statement.
pub(super) fn declaration_names(ast: &Program, statement: StmtId) -> Vec<String> {
    match ast.stmt_kind(statement) {
        StmtKind::Var(declaration) => {
            let mut names = Vec::new();
            for declarator in ast.list(declaration.declarations) {
                collect_pattern_names(ast, ast.var_declarator(*declarator).pattern, &mut names);
            }
            names
        }
        StmtKind::Function(function) => ast
            .function(function)
            .name
            .iter()
            .map(|name| ast.str(*name).to_owned())
            .collect(),
        StmtKind::Class(class) => ast
            .class(class)
            .name
            .iter()
            .map(|name| ast.str(*name).to_owned())
            .collect(),
        _ => Vec::new(),
    }
}

/// Lexical bindings (`let`, `const`, `class`) introduced directly by a
/// top-level script. Unlike `var`/function declarations these are not
/// properties of the global object, so the script frame owns their slots.
pub(super) fn collect_lexical_bindings(ast: &Program, statements: ListId) -> Vec<String> {
    let mut names = Vec::new();
    for statement in ast.list(statements) {
        collect_lexical_bindings_stmt(ast, *statement, &mut names);
    }
    names
}

fn collect_lexical_bindings_stmt(ast: &Program, statement: StmtId, names: &mut Vec<String>) {
    match ast.stmt_kind(statement) {
        StmtKind::Export(export) => {
            if let ExportKind::Declaration(declaration) = export.kind {
                collect_lexical_bindings_stmt(ast, declaration, names);
            }
        }
        StmtKind::Var(declaration) if declaration.kind != VarKind::Var => {
            for declarator in ast.list(declaration.declarations) {
                collect_pattern_names(ast, ast.var_declarator(*declarator).pattern, names);
            }
        }
        StmtKind::Class(class) => {
            if let Some(name) = ast.class(class).name {
                names.push(ast.str(name).to_owned());
            }
        }
        _ => {}
    }
}

pub(super) fn collect_direct_bindings(ast: &Program, statements: ListId) -> Vec<String> {
    let mut names = Vec::new();
    for statement in ast.list(statements) {
        collect_direct_bindings_stmt(ast, *statement, &mut names);
    }
    names
}

fn collect_direct_bindings_stmt(ast: &Program, statement: StmtId, names: &mut Vec<String>) {
    match ast.stmt_kind(statement) {
        StmtKind::Export(export) => {
            if let ExportKind::Declaration(declaration) = export.kind {
                collect_direct_bindings_stmt(ast, declaration, names);
            }
        }
        StmtKind::Var(declaration) if declaration.kind != VarKind::Var => {
            for declarator in ast.list(declaration.declarations) {
                collect_pattern_names(ast, ast.var_declarator(*declarator).pattern, names);
            }
        }
        StmtKind::Function(function) => {
            if let Some(name) = ast.function(function).name {
                names.push(ast.str(name).to_owned());
            }
        }
        StmtKind::Class(class) => {
            if let Some(name) = ast.class(class).name {
                names.push(ast.str(name).to_owned());
            }
        }
        StmtKind::Import(import) => {
            for specifier in ast.list(import.specifiers) {
                let local = match ast.import_specifier(*specifier) {
                    ImportSpecifier::Default(local)
                    | ImportSpecifier::Namespace(local)
                    | ImportSpecifier::Named { local, .. } => local,
                };
                names.push(ast.str(local).to_owned());
            }
        }
        _ => {}
    }
}

pub(super) fn comparison_op(op: BinaryOp) -> Option<CompareOp> {
    Some(match op {
        BinaryOp::Lt => CompareOp::Lt,
        BinaryOp::Le => CompareOp::Le,
        BinaryOp::Gt => CompareOp::Gt,
        BinaryOp::Ge => CompareOp::Ge,
        _ => return None,
    })
}

/// Map an AST binary operator to the compact operand used by the generic
/// local-operand bytecodes. Comparisons and object operators keep their
/// dedicated opcodes.
pub(super) fn binary_kind(op: BinaryOp) -> Option<BinaryKind> {
    match op {
        BinaryOp::Add => Some(BinaryKind::Add),
        BinaryOp::Sub => Some(BinaryKind::Sub),
        BinaryOp::Mul => Some(BinaryKind::Mul),
        BinaryOp::Div => Some(BinaryKind::Div),
        BinaryOp::Mod => Some(BinaryKind::Mod),
        BinaryOp::Exp => Some(BinaryKind::Exp),
        BinaryOp::BitAnd => Some(BinaryKind::BitAnd),
        BinaryOp::BitOr => Some(BinaryKind::BitOr),
        BinaryOp::BitXor => Some(BinaryKind::BitXor),
        BinaryOp::Shl => Some(BinaryKind::Shl),
        BinaryOp::Shr => Some(BinaryKind::Shr),
        BinaryOp::UShr => Some(BinaryKind::UShr),
        _ => None,
    }
}

pub(super) fn assign_binary_kind(op: AssignOp) -> Option<BinaryKind> {
    match op {
        AssignOp::Add => Some(BinaryKind::Add),
        AssignOp::Sub => Some(BinaryKind::Sub),
        AssignOp::Mul => Some(BinaryKind::Mul),
        AssignOp::Div => Some(BinaryKind::Div),
        AssignOp::Mod => Some(BinaryKind::Mod),
        AssignOp::Exp => Some(BinaryKind::Exp),
        AssignOp::BitAnd => Some(BinaryKind::BitAnd),
        AssignOp::BitOr => Some(BinaryKind::BitOr),
        AssignOp::BitXor => Some(BinaryKind::BitXor),
        AssignOp::Shl => Some(BinaryKind::Shl),
        AssignOp::Shr => Some(BinaryKind::Shr),
        AssignOp::UShr => Some(BinaryKind::UShr),
        _ => None,
    }
}

pub(super) fn binary_op(op: BinaryOp) -> Op {
    match op {
        BinaryOp::Add => Op::Add,
        BinaryOp::Sub => Op::Sub,
        BinaryOp::Mul => Op::Mul,
        BinaryOp::Div => Op::Div,
        BinaryOp::Mod => Op::Mod,
        BinaryOp::Exp => Op::Exp,
        BinaryOp::BitAnd => Op::BitAnd,
        BinaryOp::BitOr => Op::BitOr,
        BinaryOp::BitXor => Op::BitXor,
        BinaryOp::Shl => Op::Shl,
        BinaryOp::Shr => Op::Shr,
        BinaryOp::UShr => Op::UShr,
        BinaryOp::Eq => Op::Eq,
        BinaryOp::Ne => Op::Ne,
        BinaryOp::StrictEq => Op::StrictEq,
        BinaryOp::StrictNe => Op::StrictNe,
        BinaryOp::Lt => Op::Lt,
        BinaryOp::Le => Op::Le,
        BinaryOp::Gt => Op::Gt,
        BinaryOp::Ge => Op::Ge,
        BinaryOp::In => Op::In,
        BinaryOp::InstanceOf => Op::InstanceOf,
    }
}

pub(super) fn assign_binary_op(op: AssignOp) -> Op {
    match op {
        AssignOp::Add => Op::Add,
        AssignOp::Sub => Op::Sub,
        AssignOp::Mul => Op::Mul,
        AssignOp::Div => Op::Div,
        AssignOp::Mod => Op::Mod,
        AssignOp::Exp => Op::Exp,
        AssignOp::BitAnd => Op::BitAnd,
        AssignOp::BitOr => Op::BitOr,
        AssignOp::BitXor => Op::BitXor,
        AssignOp::Shl => Op::Shl,
        AssignOp::Shr => Op::Shr,
        AssignOp::UShr => Op::UShr,
        _ => Op::Nop,
    }
}

pub(super) fn has_use_strict(ast: &Program, statements: ListId) -> bool {
    matches!(
        ast.list(statements).first().map(|statement| ast.stmt_kind(*statement)),
        Some(StmtKind::Expr(expression))
            if matches!(
                ast.expr_kind(expression),
                ExprKind::Literal(Literal::String(value)) if ast.str(value) == "use strict"
            )
    )
}

/// True when the function body can observe its own `arguments` binding.
/// Nested non-arrow functions have their own binding and are skipped; arrows
/// capture the enclosing one and are traversed.
pub(super) fn function_uses_arguments(ast: &Program, function: FunctionId) -> bool {
    function_body_uses_arguments(ast, ast.function(function).body)
}

pub(super) fn function_body_uses_arguments(ast: &Program, body: FunctionBody) -> bool {
    match body {
        FunctionBody::Block(statements) => ast
            .list(statements)
            .iter()
            .any(|statement| uses_arguments_stmt(ast, *statement)),
        FunctionBody::Expr(expression) => uses_arguments_expr(ast, expression),
    }
}

pub(super) fn uses_arguments_stmt(ast: &Program, statement: StmtId) -> bool {
    match ast.stmt_kind(statement) {
        StmtKind::Empty
        | StmtKind::Break(_)
        | StmtKind::Continue(_)
        | StmtKind::Debugger
        | StmtKind::Import(_) => false,
        StmtKind::Export(export) => match export.kind {
            ExportKind::Default(expression) => uses_arguments_expr(ast, expression),
            ExportKind::Declaration(statement) => uses_arguments_stmt(ast, statement),
            ExportKind::Named(_) | ExportKind::All { .. } => false,
        },
        StmtKind::Expr(expression) | StmtKind::Throw(expression) => {
            uses_arguments_expr(ast, expression)
        }
        StmtKind::Block(statements) => ast
            .list(statements)
            .iter()
            .any(|statement| uses_arguments_stmt(ast, *statement)),
        StmtKind::Var(declaration) => ast.list(declaration.declarations).iter().any(|declarator| {
            let declarator = ast.var_declarator(*declarator);
            declarator.init.is_some_and(|init| uses_arguments_expr(ast, init))
                || uses_arguments_pattern(ast, declarator.pattern)
        }),
        StmtKind::Function(function) => {
            ast.function(function).is_arrow && function_uses_arguments(ast, function)
        }
        StmtKind::Class(class) => uses_arguments_class(ast, class),
        StmtKind::If {
            test,
            consequent,
            alternate,
        } => {
            uses_arguments_expr(ast, test)
                || uses_arguments_stmt(ast, consequent)
                || alternate.is_some_and(|alternate| uses_arguments_stmt(ast, alternate))
        }
        StmtKind::While { test, body } | StmtKind::DoWhile { test, body } => {
            uses_arguments_expr(ast, test) || uses_arguments_stmt(ast, body)
        }
        StmtKind::For {
            init,
            test,
            update,
            body,
        } => {
            init.is_some_and(|init| uses_arguments_for_init(ast, init))
                || test.is_some_and(|test| uses_arguments_expr(ast, test))
                || update.is_some_and(|update| uses_arguments_expr(ast, update))
                || uses_arguments_stmt(ast, body)
        }
        StmtKind::ForIn { left, right, body } | StmtKind::ForOf { left, right, body } => {
            uses_arguments_for_init(ast, left)
                || uses_arguments_expr(ast, right)
                || uses_arguments_stmt(ast, body)
        }
        StmtKind::Return(expression) => {
            expression.is_some_and(|expression| uses_arguments_expr(ast, expression))
        }
        StmtKind::Try {
            block,
            handler,
            finalizer,
        } => {
            ast.list(block)
                .iter()
                .any(|statement| uses_arguments_stmt(ast, *statement))
                || handler.is_some_and(|handler| {
                    handler
                        .param
                        .is_some_and(|param| uses_arguments_pattern(ast, param))
                        || ast
                            .list(handler.body)
                            .iter()
                            .any(|statement| uses_arguments_stmt(ast, *statement))
                })
                || finalizer.is_some_and(|finalizer| {
                    ast.list(finalizer)
                        .iter()
                        .any(|statement| uses_arguments_stmt(ast, *statement))
                })
        }
        StmtKind::Switch {
            discriminant,
            cases,
        } => {
            uses_arguments_expr(ast, discriminant)
                || ast.list(cases).iter().any(|case| {
                    let case = ast.switch_case(*case);
                    case.test.is_some_and(|test| uses_arguments_expr(ast, test))
                        || ast
                            .list(case.body)
                            .iter()
                            .any(|statement| uses_arguments_stmt(ast, *statement))
                })
        }
        StmtKind::Labeled { body, .. } => uses_arguments_stmt(ast, body),
    }
}

pub(super) fn uses_arguments_for_init(ast: &Program, init: ForInit) -> bool {
    match init {
        ForInit::Var(declaration) => ast.list(declaration.declarations).iter().any(|declarator| {
            let declarator = ast.var_declarator(*declarator);
            declarator.init.is_some_and(|init| uses_arguments_expr(ast, init))
                || uses_arguments_pattern(ast, declarator.pattern)
        }),
        ForInit::Expr(expression) => uses_arguments_expr(ast, expression),
    }
}

pub(super) fn uses_arguments_pattern(ast: &Program, pattern: PatternId) -> bool {
    match ast.pattern(pattern) {
        Pattern::Ident(_) => false,
        Pattern::Array(elements) => ast.list(elements).iter().any(|element| {
            *element != NO_NODE && uses_arguments_pattern(ast, *element)
        }),
        Pattern::Object(properties) => ast.list(properties).iter().any(|property| {
            let property = ast.object_pattern_property(*property);
            matches!(property.key, PropertyName::Computed(expression) if uses_arguments_expr(ast, expression))
                || uses_arguments_pattern(ast, property.value)
        }),
        Pattern::Rest(inner) => uses_arguments_pattern(ast, inner),
        Pattern::Assign { target, default } => {
            uses_arguments_pattern(ast, target) || uses_arguments_expr(ast, default)
        }
    }
}

pub(super) fn uses_arguments_class(ast: &Program, class: ClassId) -> bool {
    let class = ast.class(class);
    class.super_class.is_some_and(|super_class| uses_arguments_expr(ast, super_class))
        || ast.list(class.elements).iter().any(|element| {
            matches!(
                ast.class_element(*element).key,
                PropertyName::Computed(expression) if uses_arguments_expr(ast, expression)
            )
        })
}

pub(super) fn uses_arguments_expr(ast: &Program, expression: ExprId) -> bool {
    match ast.expr_kind(expression) {
        ExprKind::Ident(name) => ast.str(name) == "arguments",
        ExprKind::Literal(_) | ExprKind::This => false,
        ExprKind::Array(elements) => ast.list(elements).iter().any(|element| {
            match unpack_array_element(*element) {
                ArrayElement::Hole => false,
                ArrayElement::Expr(expression) | ArrayElement::Spread(expression) => {
                    uses_arguments_expr(ast, expression)
                }
            }
        }),
        ExprKind::Object(properties) => ast.list(properties).iter().any(|property| {
            match ast.object_property(*property) {
                ObjectProperty::KeyValue { key, value } => {
                    matches!(key, PropertyName::Computed(expression) if uses_arguments_expr(ast, expression))
                        || uses_arguments_expr(ast, value)
                }
                ObjectProperty::Shorthand(name) => ast.str(name) == "arguments",
                ObjectProperty::Method { key, function, .. } => {
                    (matches!(key, PropertyName::Computed(expression) if uses_arguments_expr(ast, expression)))
                        || (ast.function(function).is_arrow && function_uses_arguments(ast, function))
                }
                ObjectProperty::Spread(expression) => uses_arguments_expr(ast, expression),
            }
        }),
        ExprKind::Function(function) => {
            ast.function(function).is_arrow && function_uses_arguments(ast, function)
        }
        ExprKind::Arrow(function) => function_uses_arguments(ast, function),
        ExprKind::Class(class) => uses_arguments_class(ast, class),
        ExprKind::Unary { argument, .. }
        | ExprKind::Update { argument, .. }
        | ExprKind::Spread(argument)
        | ExprKind::Await(argument) => uses_arguments_expr(ast, argument),
        ExprKind::Binary { left, right, .. } | ExprKind::Logical { left, right, .. } => {
            uses_arguments_expr(ast, left) || uses_arguments_expr(ast, right)
        }
        ExprKind::Assign { target, value, .. } => {
            uses_arguments_expr(ast, target) || uses_arguments_expr(ast, value)
        }
        ExprKind::Conditional {
            test,
            consequent,
            alternate,
        } => {
            uses_arguments_expr(ast, test)
                || uses_arguments_expr(ast, consequent)
                || uses_arguments_expr(ast, alternate)
        }
        ExprKind::Sequence(expressions) => ast
            .list(expressions)
            .iter()
            .any(|expression| uses_arguments_expr(ast, *expression)),
        ExprKind::Member {
            object, property, ..
        } => {
            uses_arguments_expr(ast, object)
                || matches!(property, MemberProperty::Computed(index) if uses_arguments_expr(ast, index))
        }
        ExprKind::Call {
            callee, arguments, ..
        }
        | ExprKind::New { callee, arguments } => {
            uses_arguments_expr(ast, callee)
                || ast.list(arguments).iter().any(|argument| {
                    match unpack_argument(*argument) {
                        Argument::Expr(expression) | Argument::Spread(expression) => {
                            uses_arguments_expr(ast, expression)
                        }
                    }
                })
        }
        ExprKind::Template { expressions, .. } => ast
            .list(expressions)
            .iter()
            .any(|expression| uses_arguments_expr(ast, *expression)),
        ExprKind::TaggedTemplate {
            tag,
            expressions,
            ..
        } => {
            uses_arguments_expr(ast, tag)
                || ast
                    .list(expressions)
                    .iter()
                    .any(|expression| uses_arguments_expr(ast, *expression))
        }
        ExprKind::Yield(expression) => {
            expression.is_some_and(|expression| uses_arguments_expr(ast, expression))
        }
        ExprKind::YieldStar(expression) => uses_arguments_expr(ast, expression),
    }
}

/// Whether evaluating `expression` may reassign locals or invoke user code
/// that could change the object/index variables of a fused indexed store.
pub(super) fn expr_is_stable(ast: &Program, expression: ExprId) -> bool {
    match ast.expr_kind(expression) {
        ExprKind::Literal(_) | ExprKind::Ident(_) | ExprKind::This => true,
        ExprKind::Unary { argument, .. } => expr_is_stable(ast, argument),
        ExprKind::Binary { left, right, .. } | ExprKind::Logical { left, right, .. } => {
            expr_is_stable(ast, left) && expr_is_stable(ast, right)
        }
        ExprKind::Conditional {
            test,
            consequent,
            alternate,
        } => expr_is_stable(ast, test) && expr_is_stable(ast, consequent) && expr_is_stable(ast, alternate),
        ExprKind::Sequence(expressions) => ast
            .list(expressions)
            .iter()
            .all(|expression| expr_is_stable(ast, *expression)),
        ExprKind::Array(elements) => ast.list(elements).iter().all(|element| {
            match unpack_array_element(*element) {
                ArrayElement::Hole => true,
                ArrayElement::Expr(expression) => expr_is_stable(ast, expression),
                ArrayElement::Spread(_) => false,
            }
        }),
        ExprKind::Object(properties) => ast.list(properties).iter().all(|property| {
            match ast.object_property(*property) {
                ObjectProperty::KeyValue { key, value } => {
                    !matches!(key, PropertyName::Computed(_)) && expr_is_stable(ast, value)
                }
                ObjectProperty::Shorthand(_) => true,
                ObjectProperty::Spread(_) | ObjectProperty::Method { .. } => false,
            }
        }),
        ExprKind::Member {
            object, property, ..
        } => {
            expr_is_stable(ast, object)
                && match property {
                    MemberProperty::Ident(_) => true,
                    MemberProperty::Computed(index) => expr_is_stable(ast, index),
                }
        }
        ExprKind::Assign { .. }
        | ExprKind::Update { .. }
        | ExprKind::Call { .. }
        | ExprKind::New { .. }
        | ExprKind::Function(_)
        | ExprKind::Arrow(_)
        | ExprKind::Class(_)
        | ExprKind::Template { .. }
        | ExprKind::TaggedTemplate { .. }
        | ExprKind::Spread(_)
        | ExprKind::Await(_)
        | ExprKind::Yield(_) => false,
        ExprKind::YieldStar(_) => false,
    }
}

pub(super) fn static_property_name(ast: &Program, name: PropertyName) -> Option<String> {
    match name {
        PropertyName::Ident(value) | PropertyName::String(value) => Some(ast.str(value).to_owned()),
        PropertyName::Number(value) => Some(format_number(value)),
        PropertyName::Computed(_) => None,
    }
}

pub(super) fn format_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e21 {
        format!("{}", value as i64)
    } else {
        let mut buffer = ryu::Buffer::new();
        buffer.format(value).to_owned()
    }
}

/// Identifiers referenced from nested functions or classes inside `statements`.
///
/// These are exactly the bindings of the enclosing function that must live in
/// its environment (QuickJS marks them `is_captured` in `resolve_variables`,
/// quickjs.c:35111). The scan tracks scopes inside nested functions so that
/// references to their own parameters, locals and block bindings do not
/// produce false captures; unresolved names (globals or outer-scope bindings)
/// are kept conservatively.
pub(super) fn nested_references(ast: &Program, statements: ListId) -> HashSet<String> {
    let mut scanner = RefScanner {
        ast,
        names: HashSet::new(),
        scopes: Vec::new(),
        depth: 0,
    };
    scanner.visit_block_list(statements);
    scanner.names
}

pub(super) fn nested_references_body(ast: &Program, body: FunctionBody) -> HashSet<String> {
    let mut scanner = RefScanner {
        ast,
        names: HashSet::new(),
        scopes: Vec::new(),
        depth: 0,
    };
    match body {
        FunctionBody::Block(statements) => scanner.visit_block_list(statements),
        FunctionBody::Expr(expression) => scanner.visit_expr(expression),
    }
    scanner.names
}

struct RefScanner<'a> {
    ast: &'a Program,
    names: HashSet<String>,
    /// Lexical scopes inside nested functions/classes. The enclosing
    /// function's own scopes are intentionally absent: a reference resolving
    /// there is exactly what we want to capture.
    scopes: Vec<HashSet<String>>,
    /// Zero while scanning the enclosing function directly; positive inside
    /// nested functions, class bodies and field initializers.
    depth: usize,
}

impl RefScanner<'_> {
    #[inline]
    fn is_bound(&self, name: &str) -> bool {
        self.scopes.iter().rev().any(|scope| scope.contains(name))
    }

    fn record_name(&mut self, name: StrId) {
        if self.depth > 0 {
            let name = self.ast.str(name);
            if !self.is_bound(name) {
                self.names.insert(name.to_owned());
            }
        }
    }

    fn push_scope(&mut self, scope: HashSet<String>) {
        self.scopes.push(scope);
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn visit_block_list(&mut self, statements: ListId) {
        if self.depth == 0 {
            for statement in self.ast.list(statements) {
                self.visit_stmt(*statement);
            }
            return;
        }
        let mut scope = HashSet::new();
        for statement in self.ast.list(statements) {
            self.collect_block_binding(*statement, &mut scope);
        }
        self.push_scope(scope);
        for statement in self.ast.list(statements) {
            self.visit_stmt(*statement);
        }
        self.pop_scope();
    }

    fn collect_block_binding(&self, statement: StmtId, scope: &mut HashSet<String>) {
        match self.ast.stmt_kind(statement) {
            StmtKind::Var(declaration) if declaration.kind != VarKind::Var => {
                for declarator in self.ast.list(declaration.declarations) {
                    let declarator = self.ast.var_declarator(*declarator);
                    collect_pattern_names_into(self.ast, declarator.pattern, scope);
                }
            }
            StmtKind::Class(class) => {
                if let Some(name) = self.ast.class(class).name {
                    scope.insert(self.ast.str(name).to_owned());
                }
            }
            StmtKind::Function(function) => {
                if let Some(name) = self.ast.function(function).name {
                    scope.insert(self.ast.str(name).to_owned());
                }
            }
            StmtKind::Export(export) => {
                if let ExportKind::Declaration(declaration) = export.kind {
                    self.collect_block_binding(declaration, scope);
                }
            }
            _ => {}
        }
    }

    fn visit_stmt(&mut self, statement: StmtId) {
        match self.ast.stmt_kind(statement) {
            StmtKind::Empty
            | StmtKind::Break(_)
            | StmtKind::Continue(_)
            | StmtKind::Debugger
            | StmtKind::Import(_) => {}
            StmtKind::Expr(expression) | StmtKind::Throw(expression) => {
                self.visit_expr(expression);
            }
            StmtKind::Return(expression) => {
                if let Some(expression) = expression {
                    self.visit_expr(expression);
                }
            }
            StmtKind::Block(statements) => self.visit_block_list(statements),
            StmtKind::Var(declaration) => {
                for declarator in self.ast.list(declaration.declarations) {
                    let declarator = self.ast.var_declarator(*declarator);
                    self.visit_pattern_refs(declarator.pattern);
                    if let Some(init) = declarator.init {
                        self.visit_expr(init);
                    }
                }
            }
            StmtKind::Function(function) => self.visit_nested_function(function, false),
            StmtKind::Class(class) => self.visit_nested_class(class, false),
            StmtKind::Export(export) => match export.kind {
                ExportKind::Default(expression) => self.visit_expr(expression),
                ExportKind::Declaration(statement) => self.visit_stmt(statement),
                ExportKind::Named(_) | ExportKind::All { .. } => {}
            },
            StmtKind::If {
                test,
                consequent,
                alternate,
            } => {
                self.visit_expr(test);
                self.visit_stmt(consequent);
                if let Some(alternate) = alternate {
                    self.visit_stmt(alternate);
                }
            }
            StmtKind::While { test, body } => {
                self.visit_expr(test);
                self.visit_stmt(body);
            }
            StmtKind::DoWhile { body, test } => {
                self.visit_stmt(body);
                self.visit_expr(test);
            }
            StmtKind::For {
                init,
                test,
                update,
                body,
            } => {
                let scope = match init {
                    Some(ForInit::Var(declaration)) if declaration.kind != VarKind::Var => {
                        let mut scope = HashSet::new();
                        for declarator in self.ast.list(declaration.declarations) {
                            collect_pattern_names_into(
                                self.ast,
                                self.ast.var_declarator(*declarator).pattern,
                                &mut scope,
                            );
                        }
                        Some(scope)
                    }
                    _ => None,
                };
                let pushed = self.depth > 0 && scope.is_some();
                if pushed {
                    self.push_scope(scope.unwrap_or_default());
                }
                if let Some(init) = init {
                    match init {
                        ForInit::Var(declaration) => {
                            for declarator in self.ast.list(declaration.declarations) {
                                let declarator = self.ast.var_declarator(*declarator);
                                self.visit_pattern_refs(declarator.pattern);
                                if let Some(init) = declarator.init {
                                    self.visit_expr(init);
                                }
                            }
                        }
                        ForInit::Expr(expression) => self.visit_expr(expression),
                    }
                }
                if let Some(test) = test {
                    self.visit_expr(test);
                }
                if let Some(update) = update {
                    self.visit_expr(update);
                }
                self.visit_stmt(body);
                if pushed {
                    self.pop_scope();
                }
            }
            StmtKind::ForIn { left, right, body } | StmtKind::ForOf { left, right, body } => {
                let scope = match left {
                    ForInit::Var(declaration) if declaration.kind != VarKind::Var => {
                        let mut scope = HashSet::new();
                        for declarator in self.ast.list(declaration.declarations) {
                            collect_pattern_names_into(
                                self.ast,
                                self.ast.var_declarator(*declarator).pattern,
                                &mut scope,
                            );
                        }
                        Some(scope)
                    }
                    _ => None,
                };
                let pushed = self.depth > 0 && scope.is_some();
                if pushed {
                    self.push_scope(scope.unwrap_or_default());
                }
                match left {
                    ForInit::Var(declaration) => {
                        for declarator in self.ast.list(declaration.declarations) {
                            self.visit_pattern_refs(self.ast.var_declarator(*declarator).pattern);
                        }
                    }
                    ForInit::Expr(expression) => self.visit_expr(expression),
                }
                self.visit_expr(right);
                self.visit_stmt(body);
                if pushed {
                    self.pop_scope();
                }
            }
            StmtKind::Try {
                block,
                handler,
                finalizer,
            } => {
                self.visit_block_list(block);
                if let Some(handler) = handler {
                    let pushed = self.depth > 0 && handler.param.is_some();
                    if let Some(param) = handler.param {
                        if pushed {
                            let mut scope = HashSet::new();
                            collect_pattern_names_into(self.ast, param, &mut scope);
                            self.push_scope(scope);
                        }
                        self.visit_pattern_refs(param);
                    }
                    self.visit_block_list(handler.body);
                    if pushed {
                        self.pop_scope();
                    }
                }
                if let Some(finalizer) = finalizer {
                    self.visit_block_list(finalizer);
                }
            }
            StmtKind::Switch {
                discriminant,
                cases,
            } => {
                self.visit_expr(discriminant);
                let mut scope = HashSet::new();
                for case in self.ast.list(cases) {
                    let case = self.ast.switch_case(*case);
                    for statement in self.ast.list(case.body) {
                        self.collect_block_binding(*statement, &mut scope);
                    }
                }
                let pushed = self.depth > 0;
                if pushed {
                    self.push_scope(scope);
                }
                for case in self.ast.list(cases) {
                    let case = self.ast.switch_case(*case);
                    if let Some(test) = case.test {
                        self.visit_expr(test);
                    }
                    for statement in self.ast.list(case.body) {
                        self.visit_stmt(*statement);
                    }
                }
                if pushed {
                    self.pop_scope();
                }
            }
            StmtKind::Labeled { body, .. } => self.visit_stmt(body),
        }
    }

    fn visit_expr(&mut self, expression: ExprId) {
        match self.ast.expr_kind(expression) {
            ExprKind::Literal(_) | ExprKind::This => {}
            ExprKind::Ident(name) => self.record_name(name),
            ExprKind::Function(function) => self.visit_nested_function(function, true),
            ExprKind::Arrow(function) => self.visit_nested_function(function, false),
            ExprKind::Class(class) => self.visit_nested_class(class, true),
            ExprKind::Array(elements) => {
                for element in self.ast.list(elements) {
                    match unpack_array_element(*element) {
                        ArrayElement::Hole => {}
                        ArrayElement::Expr(expression)
                        | ArrayElement::Spread(expression) => self.visit_expr(expression),
                    }
                }
            }
            ExprKind::Object(properties) => {
                for property in self.ast.list(properties) {
                    match self.ast.object_property(*property) {
                        ObjectProperty::KeyValue { key, value } => {
                            self.visit_property_name_refs(key);
                            self.visit_expr(value);
                        }
                        ObjectProperty::Shorthand(name) => self.record_name(name),
                        ObjectProperty::Method { key, function, .. } => {
                            self.visit_property_name_refs(key);
                            self.visit_nested_function(function, false);
                        }
                        ObjectProperty::Spread(expression) => self.visit_expr(expression),
                    }
                }
            }
            ExprKind::Unary { argument, .. }
            | ExprKind::Update { argument, .. }
            | ExprKind::Spread(argument)
            | ExprKind::Await(argument)
            | ExprKind::YieldStar(argument) => self.visit_expr(argument),
            ExprKind::Yield(expression) => {
                if let Some(expression) = expression {
                    self.visit_expr(expression);
                }
            }
            ExprKind::Binary { left, right, .. } | ExprKind::Logical { left, right, .. } => {
                self.visit_expr(left);
                self.visit_expr(right);
            }
            ExprKind::Assign { target, value, .. } => {
                self.visit_expr(target);
                self.visit_expr(value);
            }
            ExprKind::Conditional {
                test,
                consequent,
                alternate,
            } => {
                self.visit_expr(test);
                self.visit_expr(consequent);
                self.visit_expr(alternate);
            }
            ExprKind::Sequence(expressions) => {
                for expression in self.ast.list(expressions) {
                    self.visit_expr(*expression);
                }
            }
            ExprKind::Member {
                object, property, ..
            } => {
                self.visit_expr(object);
                match property {
                    MemberProperty::Ident(_) => {}
                    MemberProperty::Computed(expression) => self.visit_expr(expression),
                }
            }
            ExprKind::Call {
                callee, arguments, ..
            } => {
                self.visit_expr(callee);
                for argument in self.ast.list(arguments) {
                    match unpack_argument(*argument) {
                        Argument::Expr(expression) | Argument::Spread(expression) => {
                            self.visit_expr(expression);
                        }
                    }
                }
            }
            ExprKind::New { callee, arguments } => {
                self.visit_expr(callee);
                for argument in self.ast.list(arguments) {
                    match unpack_argument(*argument) {
                        Argument::Expr(expression) | Argument::Spread(expression) => {
                            self.visit_expr(expression);
                        }
                    }
                }
            }
            ExprKind::Template { expressions, .. } => {
                for expression in self.ast.list(expressions) {
                    self.visit_expr(*expression);
                }
            }
            ExprKind::TaggedTemplate {
                tag, expressions, ..
            } => {
                self.visit_expr(tag);
                for expression in self.ast.list(expressions) {
                    self.visit_expr(*expression);
                }
            }
        }
    }

    fn visit_property_name_refs(&mut self, key: PropertyName) {
        if let PropertyName::Computed(expression) = key {
            self.visit_expr(expression);
        }
    }

    fn visit_pattern_refs(&mut self, pattern: PatternId) {
        match self.ast.pattern(pattern) {
            Pattern::Ident(_) => {}
            Pattern::Rest(inner) => self.visit_pattern_refs(inner),
            Pattern::Array(elements) => {
                for element in self.ast.list(elements) {
                    if *element != NO_NODE {
                        self.visit_pattern_refs(*element);
                    }
                }
            }
            Pattern::Object(properties) => {
                for property in self.ast.list(properties) {
                    let property = self.ast.object_pattern_property(*property);
                    self.visit_property_name_refs(property.key);
                    self.visit_pattern_refs(property.value);
                }
            }
            Pattern::Assign { target, default } => {
                self.visit_pattern_refs(target);
                self.visit_expr(default);
            }
        }
    }

    fn visit_nested_function(&mut self, function: FunctionId, bind_name: bool) {
        let function = self.ast.function(function);
        let mut scope = HashSet::new();
        if bind_name
            && let Some(name) = function.name
        {
            scope.insert(self.ast.str(name).to_owned());
        }
        for param in self.ast.list(function.params) {
            collect_pattern_names_into(self.ast, *param, &mut scope);
        }
        if let FunctionBody::Block(statements) = function.body {
            collect_var_scope_names(self.ast, statements, &mut scope);
        }
        self.push_scope(scope);
        self.depth += 1;
        for param in self.ast.list(function.params) {
            self.visit_pattern_refs(*param);
        }
        match function.body {
            FunctionBody::Block(statements) => self.visit_block_list(statements),
            FunctionBody::Expr(expression) => self.visit_expr(expression),
        }
        self.depth -= 1;
        self.pop_scope();
    }

    fn visit_nested_class(&mut self, class: ClassId, bind_name: bool) {
        let class = self.ast.class(class);
        let mut scope = HashSet::new();
        if bind_name
            && let Some(name) = class.name
        {
            scope.insert(self.ast.str(name).to_owned());
        }
        self.push_scope(scope);
        self.depth += 1;
        if let Some(super_class) = class.super_class {
            self.visit_expr(super_class);
        }
        for element in self.ast.list(class.elements) {
            let element = self.ast.class_element(*element);
            self.visit_property_name_refs(element.key);
            if let Some(value) = element.value {
                self.visit_expr(value);
            }
            if let Some(function) = element.function {
                self.visit_nested_function(function, false);
            }
        }
        self.depth -= 1;
        self.pop_scope();
    }
}

fn collect_pattern_names_into(ast: &Program, pattern: PatternId, names: &mut HashSet<String>) {
    match ast.pattern(pattern) {
        Pattern::Ident(name) => {
            names.insert(ast.str(name).to_owned());
        }
        Pattern::Assign { target, .. } => collect_pattern_names_into(ast, target, names),
        Pattern::Array(elements) => {
            for element in ast.list(elements) {
                if *element != NO_NODE {
                    collect_pattern_names_into(ast, *element, names);
                }
            }
        }
        Pattern::Object(properties) => {
            for property in ast.list(properties) {
                collect_pattern_names_into(
                    ast,
                    ast.object_pattern_property(*property).value,
                    names,
                );
            }
        }
        Pattern::Rest(inner) => collect_pattern_names_into(ast, inner, names),
    }
}

/// Function-scoped `var` bindings of a function body (not descending into
/// nested functions), used to resolve nested references accurately.
fn collect_var_scope_names(ast: &Program, statements: ListId, names: &mut HashSet<String>) {
    for statement in ast.list(statements) {
        collect_var_scope_stmt(ast, *statement, names);
    }
}

fn collect_var_scope_stmt(ast: &Program, statement: StmtId, names: &mut HashSet<String>) {
    match ast.stmt_kind(statement) {
        StmtKind::Var(declaration) if declaration.kind == VarKind::Var => {
            for declarator in ast.list(declaration.declarations) {
                collect_pattern_names_into(ast, ast.var_declarator(*declarator).pattern, names);
            }
        }
        StmtKind::Export(export) => {
            if let ExportKind::Declaration(inner) = export.kind {
                collect_var_scope_stmt(ast, inner, names);
            }
        }
        StmtKind::Block(statements) => collect_var_scope_names(ast, statements, names),
        StmtKind::If {
            consequent,
            alternate,
            ..
        } => {
            collect_var_scope_stmt(ast, consequent, names);
            if let Some(alternate) = alternate {
                collect_var_scope_stmt(ast, alternate, names);
            }
        }
        StmtKind::While { body, .. }
        | StmtKind::DoWhile { body, .. }
        | StmtKind::Labeled { body, .. } => collect_var_scope_stmt(ast, body, names),
        StmtKind::For { init, body, .. } => {
            if let Some(ForInit::Var(declaration)) = init
                && declaration.kind == VarKind::Var
            {
                for declarator in ast.list(declaration.declarations) {
                    collect_pattern_names_into(ast, ast.var_declarator(*declarator).pattern, names);
                }
            }
            collect_var_scope_stmt(ast, body, names);
        }
        StmtKind::ForIn { left, body, .. } | StmtKind::ForOf { left, body, .. } => {
            if let ForInit::Var(declaration) = left
                && declaration.kind == VarKind::Var
            {
                for declarator in ast.list(declaration.declarations) {
                    collect_pattern_names_into(ast, ast.var_declarator(*declarator).pattern, names);
                }
            }
            collect_var_scope_stmt(ast, body, names);
        }
        StmtKind::Try {
            block,
            handler,
            finalizer,
        } => {
            collect_var_scope_names(ast, block, names);
            if let Some(handler) = handler {
                collect_var_scope_names(ast, handler.body, names);
            }
            if let Some(finalizer) = finalizer {
                collect_var_scope_names(ast, finalizer, names);
            }
        }
        StmtKind::Switch { cases, .. } => {
            for case in ast.list(cases) {
                collect_var_scope_names(ast, ast.switch_case(*case).body, names);
            }
        }
        _ => {}
    }
}

/// All names declared in a function body (parameters included), excluding
/// nested function bodies and class element bodies. Used to decide whether
/// the function really needs its own environment frame.
pub(super) fn function_declared_names(
    ast: &Program,
    params: ListId,
    body: FunctionBody,
) -> HashSet<String> {
    let mut names = HashSet::new();
    for param in ast.list(params) {
        collect_pattern_names_into(ast, *param, &mut names);
    }
    if let FunctionBody::Block(statements) = body {
        collect_all_declared_names(ast, statements, &mut names);
    }
    names
}

fn collect_all_declared_names(
    ast: &Program,
    statements: ListId,
    names: &mut HashSet<String>,
) {
    for statement in ast.list(statements) {
        collect_all_declared_stmt(ast, *statement, names);
    }
}

fn collect_all_declared_stmt(ast: &Program, statement: StmtId, names: &mut HashSet<String>) {
    match ast.stmt_kind(statement) {
        StmtKind::Var(declaration) => {
            for declarator in ast.list(declaration.declarations) {
                collect_pattern_names_into(ast, ast.var_declarator(*declarator).pattern, names);
            }
        }
        StmtKind::Function(function) => {
            if let Some(name) = ast.function(function).name {
                names.insert(ast.str(name).to_owned());
            }
        }
        StmtKind::Class(class) => {
            if let Some(name) = ast.class(class).name {
                names.insert(ast.str(name).to_owned());
            }
        }
        StmtKind::Export(export) => {
            if let ExportKind::Declaration(inner) = export.kind {
                collect_all_declared_stmt(ast, inner, names);
            }
        }
        StmtKind::Import(import) => {
            for specifier in ast.list(import.specifiers) {
                let local = match ast.import_specifier(*specifier) {
                    ImportSpecifier::Default(local)
                    | ImportSpecifier::Namespace(local)
                    | ImportSpecifier::Named { local, .. } => local,
                };
                names.insert(ast.str(local).to_owned());
            }
        }
        StmtKind::Block(statements) => collect_all_declared_names(ast, statements, names),
        StmtKind::If {
            consequent,
            alternate,
            ..
        } => {
            collect_all_declared_stmt(ast, consequent, names);
            if let Some(alternate) = alternate {
                collect_all_declared_stmt(ast, alternate, names);
            }
        }
        StmtKind::While { body, .. }
        | StmtKind::DoWhile { body, .. }
        | StmtKind::Labeled { body, .. } => collect_all_declared_stmt(ast, body, names),
        StmtKind::For { init, body, .. } => {
            if let Some(ForInit::Var(declaration)) = init {
                for declarator in ast.list(declaration.declarations) {
                    collect_pattern_names_into(ast, ast.var_declarator(*declarator).pattern, names);
                }
            }
            collect_all_declared_stmt(ast, body, names);
        }
        StmtKind::ForIn { left, body, .. } | StmtKind::ForOf { left, body, .. } => {
            if let ForInit::Var(declaration) = left {
                for declarator in ast.list(declaration.declarations) {
                    collect_pattern_names_into(ast, ast.var_declarator(*declarator).pattern, names);
                }
            }
            collect_all_declared_stmt(ast, body, names);
        }
        StmtKind::Try {
            block,
            handler,
            finalizer,
        } => {
            collect_all_declared_names(ast, block, names);
            if let Some(handler) = handler {
                if let Some(param) = handler.param {
                    collect_pattern_names_into(ast, param, names);
                }
                collect_all_declared_names(ast, handler.body, names);
            }
            if let Some(finalizer) = finalizer {
                collect_all_declared_names(ast, finalizer, names);
            }
        }
        StmtKind::Switch { cases, .. } => {
            for case in ast.list(cases) {
                collect_all_declared_names(ast, ast.switch_case(*case).body, names);
            }
        }
        _ => {}
    }
}

/// Frame-owned bindings introduced by a top-level script. Top-level
/// `var`/function/import declarations live on the global object; lexical
/// declarations (and declarations inside blocks) live in the script frame.
pub(super) fn script_frame_names(ast: &Program, statements: ListId) -> HashSet<String> {
    let mut names = HashSet::new();
    for statement in ast.list(statements) {
        match ast.stmt_kind(*statement) {
            StmtKind::Var(declaration) if declaration.kind != VarKind::Var => {
                for declarator in ast.list(declaration.declarations) {
                    collect_pattern_names_into(ast, ast.var_declarator(*declarator).pattern, &mut names);
                }
            }
            StmtKind::Class(class) => {
                if let Some(name) = ast.class(class).name {
                    names.insert(ast.str(name).to_owned());
                }
            }
            StmtKind::Export(export) => {
                if let ExportKind::Declaration(inner) = export.kind {
                    collect_all_declared_stmt(ast, inner, &mut names);
                }
            }
            _ => collect_nested_frame_names(ast, *statement, &mut names),
        }
    }
    names
}

fn collect_nested_frame_names(ast: &Program, statement: StmtId, names: &mut HashSet<String>) {
    match ast.stmt_kind(statement) {
        StmtKind::Empty
        | StmtKind::Break(_)
        | StmtKind::Continue(_)
        | StmtKind::Debugger
        | StmtKind::Import(_)
        | StmtKind::Function(_) => {}
        StmtKind::Var(declaration) if declaration.kind != VarKind::Var => {
            for declarator in ast.list(declaration.declarations) {
                collect_pattern_names_into(ast, ast.var_declarator(*declarator).pattern, names);
            }
        }
        StmtKind::Class(class) => {
            if let Some(name) = ast.class(class).name {
                names.insert(ast.str(name).to_owned());
            }
        }
        StmtKind::Export(export) => {
            if let ExportKind::Declaration(inner) = export.kind {
                collect_nested_frame_names(ast, inner, names);
            }
        }
        StmtKind::Block(statements) => {
            for statement in ast.list(statements) {
                match ast.stmt_kind(*statement) {
                    StmtKind::Function(function) => {
                        if let Some(name) = ast.function(function).name {
                            names.insert(ast.str(name).to_owned());
                        }
                    }
                    _ => collect_nested_frame_names(ast, *statement, names),
                }
            }
        }
        StmtKind::If {
            consequent,
            alternate,
            ..
        } => {
            collect_nested_frame_names(ast, consequent, names);
            if let Some(alternate) = alternate {
                collect_nested_frame_names(ast, alternate, names);
            }
        }
        StmtKind::While { body, .. }
        | StmtKind::DoWhile { body, .. }
        | StmtKind::Labeled { body, .. } => collect_nested_frame_names(ast, body, names),
        StmtKind::For { init, body, .. } => {
            if let Some(ForInit::Var(declaration)) = init
                && declaration.kind != VarKind::Var
            {
                for declarator in ast.list(declaration.declarations) {
                    collect_pattern_names_into(ast, ast.var_declarator(*declarator).pattern, names);
                }
            }
            collect_nested_frame_names(ast, body, names);
        }
        StmtKind::ForIn { left, body, .. } | StmtKind::ForOf { left, body, .. } => {
            if let ForInit::Var(declaration) = left
                && declaration.kind != VarKind::Var
            {
                for declarator in ast.list(declaration.declarations) {
                    collect_pattern_names_into(ast, ast.var_declarator(*declarator).pattern, names);
                }
            }
            collect_nested_frame_names(ast, body, names);
        }
        StmtKind::Try {
            block,
            handler,
            finalizer,
        } => {
            for statement in ast.list(block) {
                collect_nested_frame_names(ast, *statement, names);
            }
            if let Some(handler) = handler {
                if let Some(param) = handler.param {
                    collect_pattern_names_into(ast, param, names);
                }
                for statement in ast.list(handler.body) {
                    collect_nested_frame_names(ast, *statement, names);
                }
            }
            if let Some(finalizer) = finalizer {
                for statement in ast.list(finalizer) {
                    collect_nested_frame_names(ast, *statement, names);
                }
            }
        }
        StmtKind::Switch { cases, .. } => {
            for case in ast.list(cases) {
                for statement in ast.list(ast.switch_case(*case).body) {
                    collect_nested_frame_names(ast, *statement, names);
                }
            }
        }
        _ => {}
    }
}
