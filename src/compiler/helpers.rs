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
/// quickjs.c:35111). The scan over-approximates shadowing in the safe
/// direction: a binding placed in the environment still behaves correctly,
/// only the flat fast path is lost.
pub(super) fn nested_references(ast: &Program, statements: ListId) -> HashSet<String> {
    let mut names = HashSet::new();
    scan_refs_statements(ast, statements, false, &mut names);
    names
}

pub(super) fn nested_references_body(ast: &Program, body: FunctionBody) -> HashSet<String> {
    let mut names = HashSet::new();
    match body {
        FunctionBody::Block(statements) => scan_refs_statements(ast, statements, false, &mut names),
        FunctionBody::Expr(expression) => scan_refs_expression(ast, expression, false, &mut names),
    }
    names
}

fn scan_refs_statements(ast: &Program, statements: ListId, nested: bool, names: &mut HashSet<String>) {
    for statement in ast.list(statements) {
        scan_refs_statement(ast, *statement, nested, names);
    }
}

fn scan_refs_statement(ast: &Program, statement: StmtId, nested: bool, names: &mut HashSet<String>) {
    match ast.stmt_kind(statement) {
        StmtKind::Empty
        | StmtKind::Break(_)
        | StmtKind::Continue(_)
        | StmtKind::Debugger
        | StmtKind::Import(_) => {}
        StmtKind::Expr(expression) | StmtKind::Throw(expression) => {
            scan_refs_expression(ast, expression, nested, names);
        }
        StmtKind::Return(expression) => {
            if let Some(expression) = expression {
                scan_refs_expression(ast, expression, nested, names);
            }
        }
        StmtKind::Block(statements) => scan_refs_statements(ast, statements, nested, names),
        StmtKind::Var(declaration) => scan_refs_declaration(ast, declaration, nested, names),
        StmtKind::Function(function) => scan_refs_function(ast, function, names),
        StmtKind::Class(class) => scan_refs_class(ast, class, names),
        StmtKind::Export(export) => match export.kind {
            ExportKind::Default(expression) => scan_refs_expression(ast, expression, nested, names),
            ExportKind::Declaration(statement) => scan_refs_statement(ast, statement, nested, names),
            ExportKind::Named(_) | ExportKind::All { .. } => {}
        },
        StmtKind::If {
            test,
            consequent,
            alternate,
        } => {
            scan_refs_expression(ast, test, nested, names);
            scan_refs_statement(ast, consequent, nested, names);
            if let Some(alternate) = alternate {
                scan_refs_statement(ast, alternate, nested, names);
            }
        }
        StmtKind::While { test, body } => {
            scan_refs_expression(ast, test, nested, names);
            scan_refs_statement(ast, body, nested, names);
        }
        StmtKind::DoWhile { body, test } => {
            scan_refs_statement(ast, body, nested, names);
            scan_refs_expression(ast, test, nested, names);
        }
        StmtKind::For {
            init,
            test,
            update,
            body,
        } => {
            if let Some(init) = init {
                match init {
                    ForInit::Var(declaration) => scan_refs_declaration(ast, declaration, nested, names),
                    ForInit::Expr(expression) => scan_refs_expression(ast, expression, nested, names),
                }
            }
            if let Some(test) = test {
                scan_refs_expression(ast, test, nested, names);
            }
            if let Some(update) = update {
                scan_refs_expression(ast, update, nested, names);
            }
            scan_refs_statement(ast, body, nested, names);
        }
        StmtKind::ForIn { left, right, body } | StmtKind::ForOf { left, right, body } => {
            match left {
                ForInit::Var(declaration) => scan_refs_declaration(ast, declaration, nested, names),
                ForInit::Expr(expression) => scan_refs_expression(ast, expression, nested, names),
            }
            scan_refs_expression(ast, right, nested, names);
            scan_refs_statement(ast, body, nested, names);
        }
        StmtKind::Try {
            block,
            handler,
            finalizer,
        } => {
            scan_refs_statements(ast, block, nested, names);
            if let Some(handler) = handler {
                if let Some(param) = handler.param {
                    scan_refs_pattern(ast, param, nested, names);
                }
                scan_refs_statements(ast, handler.body, nested, names);
            }
            if let Some(finalizer) = finalizer {
                scan_refs_statements(ast, finalizer, nested, names);
            }
        }
        StmtKind::Switch {
            discriminant,
            cases,
        } => {
            scan_refs_expression(ast, discriminant, nested, names);
            for case in ast.list(cases) {
                let case = ast.switch_case(*case);
                if let Some(test) = case.test {
                    scan_refs_expression(ast, test, nested, names);
                }
                scan_refs_statements(ast, case.body, nested, names);
            }
        }
        StmtKind::Labeled { body, .. } => scan_refs_statement(ast, body, nested, names),
    }
}

fn scan_refs_declaration(ast: &Program, declaration: VarDecl, nested: bool, names: &mut HashSet<String>) {
    for declarator in ast.list(declaration.declarations) {
        let declarator = ast.var_declarator(*declarator);
        scan_refs_pattern(ast, declarator.pattern, nested, names);
        if let Some(init) = declarator.init {
            scan_refs_expression(ast, init, nested, names);
        }
    }
}

/// Only default values and computed keys are references; the bound names are
/// declarations of the nested scope.
fn scan_refs_pattern(ast: &Program, pattern: PatternId, nested: bool, names: &mut HashSet<String>) {
    match ast.pattern(pattern) {
        Pattern::Ident(_) => {}
        Pattern::Rest(inner) => scan_refs_pattern(ast, inner, nested, names),
        Pattern::Array(elements) => {
            for element in ast.list(elements) {
                if *element != NO_NODE {
                    scan_refs_pattern(ast, *element, nested, names);
                }
            }
        }
        Pattern::Object(properties) => {
            for property in ast.list(properties) {
                let property = ast.object_pattern_property(*property);
                if let PropertyName::Computed(expression) = property.key {
                    scan_refs_expression(ast, expression, nested, names);
                }
                scan_refs_pattern(ast, property.value, nested, names);
            }
        }
        Pattern::Assign { target, default } => {
            scan_refs_pattern(ast, target, nested, names);
            scan_refs_expression(ast, default, nested, names);
        }
    }
}

fn scan_refs_function(ast: &Program, function: FunctionId, names: &mut HashSet<String>) {
    let function = ast.function(function);
    for param in ast.list(function.params) {
        scan_refs_pattern(ast, *param, true, names);
    }
    match function.body {
        FunctionBody::Block(statements) => scan_refs_statements(ast, statements, true, names),
        FunctionBody::Expr(expression) => scan_refs_expression(ast, expression, true, names),
    }
}

fn scan_refs_class(ast: &Program, class: ClassId, names: &mut HashSet<String>) {
    let class = ast.class(class);
    if let Some(super_class) = class.super_class {
        scan_refs_expression(ast, super_class, true, names);
    }
    for element in ast.list(class.elements) {
        let element = ast.class_element(*element);
        if let PropertyName::Computed(expression) = element.key {
            scan_refs_expression(ast, expression, true, names);
        }
        if let Some(value) = element.value {
            scan_refs_expression(ast, value, true, names);
        }
        if let Some(function) = element.function {
            scan_refs_function(ast, function, names);
        }
    }
}

fn scan_refs_expression(ast: &Program, expression: ExprId, nested: bool, names: &mut HashSet<String>) {
    match ast.expr_kind(expression) {
        ExprKind::Literal(_) | ExprKind::This => {}
        ExprKind::Ident(name) => {
            if nested {
                names.insert(ast.str(name).to_owned());
            }
        }
        ExprKind::Function(function) | ExprKind::Arrow(function) => {
            scan_refs_function(ast, function, names);
        }
        ExprKind::Class(class) => scan_refs_class(ast, class, names),
        ExprKind::Array(elements) => {
            for element in ast.list(elements) {
                match unpack_array_element(*element) {
                    ArrayElement::Hole => {}
                    ArrayElement::Expr(expression) | ArrayElement::Spread(expression) => {
                        scan_refs_expression(ast, expression, nested, names);
                    }
                }
            }
        }
        ExprKind::Object(properties) => {
            for property in ast.list(properties) {
                match ast.object_property(*property) {
                    ObjectProperty::KeyValue { key, value } => {
                        if let PropertyName::Computed(expression) = key {
                            scan_refs_expression(ast, expression, nested, names);
                        }
                        scan_refs_expression(ast, value, nested, names);
                    }
                    ObjectProperty::Shorthand(name) => {
                        if nested {
                            names.insert(ast.str(name).to_owned());
                        }
                    }
                    ObjectProperty::Spread(expression) => {
                        scan_refs_expression(ast, expression, nested, names);
                    }
                    ObjectProperty::Method { key, function, .. } => {
                        if let PropertyName::Computed(expression) = key {
                            scan_refs_expression(ast, expression, nested, names);
                        }
                        scan_refs_function(ast, function, names);
                    }
                }
            }
        }
        ExprKind::Unary { argument, .. }
        | ExprKind::Update { argument, .. }
        | ExprKind::Spread(argument)
        | ExprKind::Await(argument)
        | ExprKind::YieldStar(argument) => scan_refs_expression(ast, argument, nested, names),
        ExprKind::Yield(argument) => {
            if let Some(argument) = argument {
                scan_refs_expression(ast, argument, nested, names);
            }
        }
        ExprKind::Binary { left, right, .. } | ExprKind::Logical { left, right, .. } => {
            scan_refs_expression(ast, left, nested, names);
            scan_refs_expression(ast, right, nested, names);
        }
        ExprKind::Assign { target, value, .. } => {
            scan_refs_expression(ast, target, nested, names);
            scan_refs_expression(ast, value, nested, names);
        }
        ExprKind::Conditional {
            test,
            consequent,
            alternate,
        } => {
            scan_refs_expression(ast, test, nested, names);
            scan_refs_expression(ast, consequent, nested, names);
            scan_refs_expression(ast, alternate, nested, names);
        }
        ExprKind::Sequence(expressions) => {
            for expression in ast.list(expressions) {
                scan_refs_expression(ast, *expression, nested, names);
            }
        }
        ExprKind::Member {
            object, property, ..
        } => {
            scan_refs_expression(ast, object, nested, names);
            if let MemberProperty::Computed(expression) = property {
                scan_refs_expression(ast, expression, nested, names);
            }
        }
        ExprKind::Call { callee, arguments, .. } => {
            scan_refs_expression(ast, callee, nested, names);
            for argument in ast.list(arguments) {
                match unpack_argument(*argument) {
                    Argument::Expr(expression) | Argument::Spread(expression) => {
                        scan_refs_expression(ast, expression, nested, names);
                    }
                }
            }
        }
        ExprKind::New { callee, arguments } => {
            scan_refs_expression(ast, callee, nested, names);
            for argument in ast.list(arguments) {
                match unpack_argument(*argument) {
                    Argument::Expr(expression) | Argument::Spread(expression) => {
                        scan_refs_expression(ast, expression, nested, names);
                    }
                }
            }
        }
        ExprKind::Template { expressions, .. } => {
            for expression in ast.list(expressions) {
                scan_refs_expression(ast, *expression, nested, names);
            }
        }
        ExprKind::TaggedTemplate {
            tag,
            expressions,
            ..
        } => {
            scan_refs_expression(ast, tag, nested, names);
            for expression in ast.list(expressions) {
                scan_refs_expression(ast, *expression, nested, names);
            }
        }
    }
}
