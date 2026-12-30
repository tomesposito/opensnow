use super::{ai_provider::Provider, *};
const ONE: &str = "SELECT ai_complete('hello')";
const SAMPLE: &str = "SELECT id, subject, ai_summarize(body) AS summary
FROM (
  SELECT id, subject, body
  FROM support_tickets
  ORDER BY id LIMIT 5
) AS sample
ORDER BY id";

async fn exercise(server: &McpServer, auth: Option<&str>, provider: &Provider) -> Vec<Value> {
    let tool = |name: &'static str, args: Value| call(server, name, args, auth);
    let query = |sql: &str| tool("query", json!({"sql":sql}));
    let save = |form: Value| tool("set_ai_provider", form);
    let records = || tool("cost_records", json!({}));
    let count = provider.count();
    let list = tool("list_ai_functions", json!({})).await;
    assert_eq!(list["functions"].as_array().unwrap().len(), 5);
    assert!(list["provider"].is_null());
    assert!(query(ONE).await["__error"]
        .as_str()
        .unwrap()
        .contains("not set up"));
    let mut test = provider.form();
    test["test_only"] = json!(true);
    let result = save(test).await;
    assert_eq!(result["model"], "reported-model", "{result}");
    assert!(tool("get_ai_provider", json!({})).await["provider"].is_null());
    let state = save(provider.form()).await;
    assert_eq!(state["provider"]["enabled"], false, "{state}");
    assert!(!state.to_string().contains("credential") && !state.to_string().contains("test-key"));
    assert!(query(ONE).await["__error"]
        .as_str()
        .unwrap()
        .contains("turned off"));
    assert_eq!(records().await["records"], json!([]));
    assert_eq!(provider.count(), count + 1);
    let state = save(json!({"enabled":true,"credential":""})).await;
    assert_eq!(state["provider"]["enabled"], true);
    let list = tool("list_ai_functions", json!({})).await;
    assert_eq!(list["provider"], "Ticket AI");
    let sql = "SELECT ai_complete('hello'), ai_summarize('story'), ai_sentiment('story'),
             ai_classify('story','bug, billing'), ai_extract('story','When?')";
    let run = query(sql).await;
    assert_eq!(
        run["rows"],
        json!([["OK", "A short summary", "0.75", "billing", "Friday"]]),
        "{run}"
    );
    assert_eq!(
        run["ai_usage"],
        json!({"provider":"Ticket AI","model":"example","calls":5,"prompt_tokens":35,"completion_tokens":5})
    );
    assert_eq!(run["definitions_used"], json!([]));
    {
        let l = provider.log.lock().unwrap();
        let req = &l.requests[count..];
        assert!(l.authorized[count..].iter().all(|&a| a));
        assert_eq!(req[0]["max_tokens"], 1);
        assert_eq!(
            req[1]["messages"],
            json!([{"role":"user","content":"hello"}])
        );
        assert_eq!(req[1]["model"], "example");
        let mut limits = req[1..]
            .iter()
            .map(|r| r["max_tokens"].as_u64().unwrap())
            .collect::<Vec<_>>();
        limits.sort();
        assert_eq!(limits, [16, 16, 512, 512, 1024]);
        assert!(req.iter().any(|r| r["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("When?")));
    }
    let null=query("SELECT ai_complete(NULL),ai_classify('a',NULL),ai_extract(NULL,'q'),ai_sentiment(NULL),ai_summarize(NULL)").await;
    assert_eq!(
        null["rows"],
        json!([[null, null, null, null, null]]),
        "{null}"
    );
    assert!(null["ai_usage"].is_null());
    assert_eq!(provider.count(), count + 6);
    let omitted = query("SELECT ai_complete('omit')").await;
    assert_eq!(omitted["ai_usage"]["calls"], 1);
    assert!(
        omitted["ai_usage"]["prompt_tokens"].is_null()
            && omitted["ai_usage"]["completion_tokens"].is_null()
    );
    let values = (1..=128)
        .rev()
        .map(|n| format!("({n},'Subject','ticket {n}')"))
        .collect::<Vec<_>>()
        .join(",");
    for sql in [
        "CREATE TABLE support_tickets (id BIGINT NOT NULL, subject VARCHAR, body VARCHAR)"
            .to_owned(),
        format!("INSERT INTO support_tickets VALUES {values}"),
    ] {
        let out = tool("execute_write", json!({"sql":sql})).await;
        assert!(out["__error"].is_null(), "{out}");
        assert_eq!(out["ai_usage"], Value::Null);
    }
    let sample = query(SAMPLE).await;
    assert_eq!(sample["row_count"], 5, "{sample}");
    assert_eq!(sample["ai_usage"], run["ai_usage"]);
    let start = provider.count();
    let fail = query("SELECT ai_sentiment(body) FROM support_tickets").await;
    assert!(
        fail["__error"]
            .as_str()
            .unwrap()
            .contains("100 provider calls"),
        "{fail}"
    );
    assert!(fail["rows"].is_null());
    assert_eq!(provider.count(), start + 100);
    let history = records().await;
    let rows = history["records"].as_array().unwrap();
    assert_eq!(rows.len(), 7);
    assert_eq!(rows[0]["ai_usage"], run["ai_usage"]);
    assert_eq!(rows[5]["ai_usage"], sample["ai_usage"]);
    assert_eq!(rows[6]["status"], "failed");
    assert_eq!(rows[6]["ai_usage"]["calls"], 100);
    assert_eq!(rows[6]["ai_usage"]["prompt_tokens"], 700);
    assert_eq!(rows[6]["ai_usage"]["completion_tokens"], 100);
    let filtered=query("WITH t AS (SELECT body FROM support_tickets ORDER BY id LIMIT 2) SELECT body FROM t WHERE ai_sentiment(body)>0").await;
    assert_eq!(filtered["ai_usage"]["calls"], 2, "{filtered}");
    let state = save(json!({"monthly_token_cap":896})).await;
    assert_eq!(state["month"]["tokens"], 896, "{state}");
    let refused = query(ONE).await;
    assert!(
        refused["__error"]
            .as_str()
            .unwrap()
            .contains("monthly AI token cap"),
        "{refused}"
    );
    assert_eq!(records().await["records"].as_array().unwrap().len(), 8);
    assert_eq!(provider.count(), start + 102);
    save(json!({"monthly_token_cap":null})).await;
    for (input, reason) in [
        ("401", "rejected"),
        ("403", "rejected"),
        ("429", "rate limiting"),
        ("500", "did not answer"),
        ("malformed", "did not answer"),
    ] {
        let fail = query(&format!("SELECT ai_complete('{input}')")).await;
        assert!(fail["__error"].as_str().unwrap().contains(reason), "{fail}");
        let state = tool("get_ai_provider", json!({})).await;
        assert!(state["provider"]["last_error"]
            .as_str()
            .unwrap()
            .contains(reason));
        assert!(state["provider"]["last_error_at"].is_string());
        let history = records().await;
        let r = history["records"].as_array().unwrap().last().unwrap();
        assert_eq!(r["ai_usage"]["calls"], 1);
        assert_eq!(r["status"], "failed");
        for output in [state, history, fail] {
            assert!(
                !output.to_string().contains("test-key")
                    && !output.to_string().contains("private-provider-error")
            );
        }
    }
    let ok = query(ONE).await;
    assert_eq!(ok["ai_usage"]["calls"], 1);
    assert!(tool("get_ai_provider", json!({})).await["provider"]["last_error"].is_null());
    assert_eq!(provider.count(), start + 108);
    assert!(tool("delete_ai_provider", json!({})).await["provider"].is_null());
    assert!(query(ONE).await["__error"]
        .as_str()
        .unwrap()
        .contains("not set up"));
    let history = records().await;
    assert_eq!(history["records"].as_array().unwrap().len(), 14);
    vec![
        run["rows"].clone(),
        sample["rows"].clone(),
        filtered["rows"].clone(),
        json!(history["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| &r["ai_usage"])
            .collect::<Vec<_>>()),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ai_hosted_and_local_parity() -> TestResult {
    let temp = tempfile::tempdir()?;
    let provider = Provider::start().await;
    let local = McpServer::local(LocalDb::open(temp.path(), None).await?);
    let expected = exercise(&local, None, &provider).await;
    assert!((2..=8).contains(&provider.log.lock().unwrap().peak));
    let Some(fx) = setup("ai").await? else {
        return Ok(());
    };
    let tenant = fx
        .plane
        .provision_tenant("first", "admin", "password-123", None, None, None)
        .await?;
    let server = McpServer::hosted(fx.plane.clone());
    let actual = exercise(&server, Some(&tenant.token), &provider).await;
    assert_eq!(actual, expected);
    fx.teardown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ai_contracts_local_reopen_and_timeout() -> TestResult {
    use opensnow_control::ai::Action;
    let temp = tempfile::tempdir()?;
    let provider = Provider::start().await;
    let db = LocalDb::open(temp.path(), None).await?;
    let mut form = provider.form();
    form["credential"] = json!("");
    form["enabled"] = json!(true);
    db.ai_provider(Action::Save(&form)).await?;
    drop(db);
    let db = LocalDb::open(temp.path(), None).await?;
    let bad_categories = vec!["x"; 21].join(",");
    for (sql, reason) in [
        ("SELECT ai_complete(repeat('a', 24001))", "24,000"),
        (&format!("SELECT ai_classify('a','{bad_categories}')"), "20"),
    ] {
        let err = db.execute(sql).await.unwrap_err().to_string();
        assert!(err.contains(reason), "{err}");
    }
    assert_eq!(provider.count(), 0);
    for (sql, reason) in [
        (
            "SELECT ai_classify('bad-label','bug, billing')",
            "categories",
        ),
        ("SELECT ai_sentiment('outside')", "-1 to 1"),
        ("SELECT ai_complete('slow')", "did not answer"),
    ] {
        let err = db.execute(sql).await.unwrap_err().to_string();
        assert!(err.contains(reason), "{err}");
    }
    assert_eq!(provider.count(), 3);
    assert!(provider.log.lock().unwrap().authorized.iter().all(|a| !a));
    let costs = db.cost_records().await?;
    assert_eq!(costs.len(), 5);
    assert!(costs[4].elapsed.as_secs() >= 15);
    assert_eq!(costs[4].ai_usage.as_ref().unwrap().calls, 1);
    Ok(())
}

#[tokio::test]
async fn ai_guards_preempt_planning_and_prepared_execution() -> TestResult {
    let temp = tempfile::tempdir()?;
    let db = LocalDb::open(temp.path(), None).await?;
    let provider = Provider::start().await;
    let mut form = provider.form();
    form["enabled"] = json!(true);
    db.ai_provider(opensnow_control::ai::Action::Save(&form))
        .await?;
    let nine = vec!["ai_complete('a')"; 9].join(",");
    for (sql,rule) in [
        ("SELECT 1 GROUP BY ai_complete('a')","GROUP BY"),
        ("SELECT ai_complete('a') AS label GROUP BY label","GROUP BY"),
        ("SELECT ai_complete('a') GROUP BY 1","GROUP BY"),
        ("SELECT ai_complete('a') GROUP BY ((1))","GROUP BY"),
        ("SELECT ai_complete('a') GROUP BY ALL","GROUP BY"),
        ("SELECT 1 HAVING ai_sentiment('a') > 0","HAVING"),
        ("SELECT ai_complete('a') ORDER BY ai_complete('a')","ORDER BY"),
        ("SELECT * FROM t JOIN u ON ai_sentiment(t.a)>0","join"),
        ("SELECT MAX(LOWER(AI_COMPLETE('a')))","aggregate"),
        ("SELECT COUNT(*) FILTER (WHERE ai_sentiment('a')>0)","aggregate"),
        ("SELECT LAG(ai_complete('a')) OVER ()","window"),
        ("SELECT ai_complete('a') OVER ()","window"),
        ("SELECT ai_extract(ai_summarize('a'),'b')","nested"),
        ("UPDATE t SET a=ai_complete('a')","UPDATE"),
        ("DELETE FROM t WHERE ai_sentiment(a)>0","DELETE"),
        ("MERGE INTO t USING (SELECT ai_complete('a') AS a) u ON t.a=u.a WHEN MATCHED THEN DELETE","MERGE"),
        (&format!("SELECT {nine}"),"8"),
    ] {
        let err=db.execute(sql).await.unwrap_err().to_string();
        assert!(err.contains(rule) && !err.contains("Internal error"),"{sql}: {err}");
        let parse=opensnow_control::definitions::guard_prepared_sql("local",sql).unwrap_err();
        assert_eq!(parse.to_string(),err);
    }
    assert_eq!(provider.count(), 0);
    assert!(db.cost_records().await?.is_empty());
    assert!(db
        .execute("SELECT 'ai_summarize(body)'")
        .await?
        .ai_usage
        .is_none());
    let valid = db
        .execute("SELECT MAX(summary) FROM (SELECT ai_summarize('a') AS summary) s")
        .await?;
    assert_eq!(valid.ai_usage.unwrap().calls, 1);
    Ok(())
}

#[tokio::test]
async fn ai_local_monthly_cap_survives_reopen_and_counts_writes() -> TestResult {
    use opensnow_control::ai::Action;
    let temp = tempfile::tempdir()?;
    let provider = Provider::start().await;
    let mut form = provider.form();
    form["enabled"] = json!(true);
    form["monthly_token_cap"] = json!(8);
    let db = LocalDb::open(temp.path(), None).await?;
    db.ai_provider(Action::Save(&form)).await?;
    db.execute("CREATE TABLE answers (body VARCHAR)").await?;
    let run = db
        .execute("INSERT INTO answers SELECT ai_complete('hello')")
        .await?;
    assert_eq!(run.ai_usage.unwrap().calls, 1);
    drop(db);
    let db = LocalDb::open(temp.path(), None).await?;
    assert_eq!(db.ai_provider(Action::Get).await?["month"]["tokens"], 8);
    assert!(db
        .execute(ONE)
        .await
        .unwrap_err()
        .to_string()
        .contains("monthly AI token cap"));
    assert_eq!(provider.count(), 1);
    assert!(db.cost_records().await?.is_empty());
    Ok(())
}
