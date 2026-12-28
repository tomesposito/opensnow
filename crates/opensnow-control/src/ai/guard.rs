//! Only projection and filter expressions have an async execution path.
//! Check syntax before planning, including calls in expanded definitions.
use std::{collections::HashSet, ops::ControlFlow, sync::LazyLock};

use crate::{service::parse_statement, ControlError, Result};
use sqlparser::ast::{
    visit_expressions, Expr, GroupByExpr, Query, Select, SelectItem, Statement, Visit, Visitor,
};

static AGGREGATES: LazyLock<HashSet<String>> = LazyLock::new(|| {
    let mut names = HashSet::new();
    for f in datafusion::functions_aggregate::all_default_aggregate_functions() {
        names.insert(f.name().to_owned());
        names.extend(f.aliases().iter().cloned());
    }
    names
});

pub fn check_sql(sql: &str) -> Result<bool> {
    if !sql
        .as_bytes()
        .windows(3)
        .any(|s| s.eq_ignore_ascii_case(b"ai_"))
    {
        return Ok(false);
    }
    let (statement, _) = parse_statement(sql)?;
    let mut guard = Guard::default();
    if let ControlFlow::Break(reason) = statement.visit(&mut guard) {
        return Err(ControlError::InvalidInput(reason.into()));
    }
    Ok(guard.sites > 0)
}

#[derive(Clone, Copy, Default)]
struct Position {
    permitted: bool,
    forbidden: Option<&'static str>,
}

#[derive(Default)]
struct Guard {
    sites: usize,
    // Node identity, never dereferenced. Structural equality would allow an
    // ORDER BY call identical to a permitted SELECT expression.
    roots: HashSet<*const Expr>,
    position: Position,
    stack: Vec<Position>,
}

impl Visitor for Guard {
    type Break = &'static str;

    fn pre_visit_statement(&mut self, stmt: &Statement) -> ControlFlow<Self::Break> {
        if matches!(
            stmt,
            Statement::Update { .. } | Statement::Delete(_) | Statement::Merge { .. }
        ) {
            self.position.forbidden =
                Some("AI functions cannot be used in UPDATE, DELETE or MERGE");
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_select(&mut self, select: &Select) -> ControlFlow<Self::Break> {
        // DataFusion substitutes projection aliases and ordinals in GROUP
        // BY before the async projection can run. Treat those expressions
        // as grouping keys too, including the implicit GROUP BY ALL list.
        let mut aliases = HashSet::new();
        let mut ordinals = HashSet::new();
        if let GroupByExpr::Expressions(keys, _) = &select.group_by {
            for key in keys {
                let mut number = key;
                while let Expr::Nested(inner)
                | Expr::UnaryOp {
                    op: sqlparser::ast::UnaryOperator::Plus,
                    expr: inner,
                } = number
                {
                    number = inner;
                }
                if let Expr::Value(value) = number {
                    if let sqlparser::ast::Value::Number(digits, _) = &value.value {
                        if let Ok(pos) = digits.parse::<usize>() {
                            ordinals.insert(pos);
                        }
                    }
                }
                let _ = visit_expressions(key, |expr| {
                    if let Expr::Identifier(ident) = expr {
                        aliases.insert(ident.value.to_ascii_lowercase());
                    }
                    ControlFlow::<()>::Continue(())
                });
            }
        }
        let mut wildcard = false;
        for (i, item) in select.projection.iter().enumerate() {
            // A wildcard before this item has unknown width at Parse.
            wildcard |= matches!(
                item,
                SelectItem::Wildcard(_) | SelectItem::QualifiedWildcard(..)
            );
            if wildcard && ordinals.iter().any(|pos| *pos > i) {
                continue;
            }
            if matches!(select.group_by, GroupByExpr::All(_)) || ordinals.contains(&(i + 1)) {
                continue;
            }
            match item {
                SelectItem::ExprWithAlias { alias, .. }
                    if aliases.contains(&alias.value.to_ascii_lowercase()) => {}
                SelectItem::UnnamedExpr(e)
                | SelectItem::ExprWithAlias { expr: e, .. }
                | SelectItem::ExprWithAliases { expr: e, .. } => {
                    self.roots.insert(e);
                }
                _ => {}
            }
        }
        if let Some(e) = &select.selection {
            self.roots.insert(e);
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_query(&mut self, _: &Query) -> ControlFlow<Self::Break> {
        self.stack.push(self.position);
        self.position.permitted = false;
        ControlFlow::Continue(())
    }

    fn post_visit_query(&mut self, _: &Query) -> ControlFlow<Self::Break> {
        self.position = self.stack.pop().unwrap();
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        self.stack.push(self.position);
        self.position.permitted |= self.roots.contains(&std::ptr::from_ref(expr));
        if let Expr::Function(f) = expr {
            let name = f.name.to_string().to_ascii_lowercase();
            if super::FUNCTIONS
                .iter()
                .any(|function| function.name == name)
            {
                if let Some(reason) = self.position.forbidden {
                    return ControlFlow::Break(reason);
                }
                if f.over.is_some() {
                    return ControlFlow::Break("AI functions cannot be used as window functions");
                }
                if !self.position.permitted {
                    return ControlFlow::Break("AI functions are allowed only in SELECT and WHERE. For GROUP BY, HAVING, ORDER BY or join conditions, compute the AI column in a subquery first.");
                }
                self.sites += 1;
                if self.sites > 8 {
                    return ControlFlow::Break(
                        "A statement can contain at most 8 AI function call sites",
                    );
                }
                self.position.forbidden =
                    Some("AI functions cannot be nested inside another AI function");
            } else if f.over.is_some()
                || AGGREGATES.contains(&name)
                || f.filter.is_some()
                || !f.within_group.is_empty()
            {
                self.position.forbidden.get_or_insert(
                    "AI functions cannot be used inside aggregate or window functions",
                );
            }
        }
        ControlFlow::Continue(())
    }

    fn post_visit_expr(&mut self, _: &Expr) -> ControlFlow<Self::Break> {
        self.position = self.stack.pop().unwrap();
        ControlFlow::Continue(())
    }
}
