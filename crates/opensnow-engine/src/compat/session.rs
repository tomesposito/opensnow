use std::ops::{ControlFlow, Deref};

use datafusion::{
    error::Result,
    prelude::{DataFrame, SQLOptions, SessionContext},
    sql::{
        parser::{CopyToSource, Statement},
        sqlparser::ast::{
            visit_expressions_mut, Expr, FunctionArg, FunctionArgExpr, FunctionArguments, Value,
        },
    },
};

use super::dates::Unit;

/// A DataFusion session with opensnow's SQL compatibility rules.
#[derive(Clone)]
pub struct QuerySession(pub(crate) SessionContext);

impl Deref for QuerySession {
    type Target = SessionContext;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl QuerySession {
    pub async fn sql(&self, sql: &str) -> Result<DataFrame> {
        self.sql_with_options(sql, SQLOptions::new()).await
    }

    pub async fn sql_with_options(&self, sql: &str, options: SQLOptions) -> Result<DataFrame> {
        // The planner resolves identifiers before FunctionRewrite can see the
        // call. Use the same parse, plan, verify and execute steps as DataFusion,
        // changing only known unit arguments in the parsed statement.
        let state = self.state();
        let mut statement =
            state.sql_to_statement(sql, &state.config_options().sql_parser.dialect)?;
        normalize_units(&mut statement);
        let plan = state.statement_to_plan(statement).await?;
        options.verify_plan(&plan)?;
        self.execute_logical_plan(plan).await
    }
}

fn normalize_units(statement: &mut Statement) {
    let visit = |expr: &mut Expr| {
        if let Expr::Function(call) = expr {
            normalize_call(call);
        }
        ControlFlow::<()>::Continue(())
    };
    match statement {
        Statement::Statement(stmt) => {
            let _ = visit_expressions_mut(stmt, visit);
        }
        Statement::Explain(explain) => normalize_units(&mut explain.statement),
        Statement::CopyTo(copy) => {
            if let CopyToSource::Query(query) = &mut copy.source {
                let _ = visit_expressions_mut(query, visit);
            }
        }
        _ => {}
    }
}

fn normalize_call(call: &mut datafusion::sql::sqlparser::ast::Function) {
    let [name] = call.name.0.as_slice() else {
        return;
    };
    let Some(name) = name.as_ident().filter(|n| n.quote_style.is_none()) else {
        return;
    };
    let FunctionArguments::List(args) = &mut call.args else {
        return;
    };
    let index = match name.value.to_ascii_lowercase().as_str() {
        "dateadd" | "timeadd" | "timestampadd" | "datediff" | "timediff" | "timestampdiff" => 0,
        "last_day" => 1,
        _ => return,
    };
    let Some(FunctionArg::Unnamed(FunctionArgExpr::Expr(arg))) = args.args.get_mut(index) else {
        return;
    };
    if let Expr::Identifier(id) = arg {
        if id.quote_style.is_none() && Unit::parse(&id.value).is_some() {
            *arg = Expr::Value(Value::SingleQuotedString(id.value.clone()).into());
        }
    }
}
