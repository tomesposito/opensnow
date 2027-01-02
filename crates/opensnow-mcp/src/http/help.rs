//! Public help is an explicit catalog. Request paths never touch the filesystem.
use super::{json_response, Response};
use pulldown_cmark::{html, Event, HeadingLevel, Parser, Tag};
use serde_json::json;
use std::fmt::Write;

struct Guide {
    slug: &'static str,
    title: &'static str,
    summary: &'static str,
    source: &'static str,
}

const GROUPS: &[(&str, &[Guide])] = &[
    (
        "Getting started",
        &[Guide {
            slug: "get-started",
            title: "Sign in and run your first query",
            summary: "Get your sign-in details, sign in, and see a first result with its cost.",
            source: include_str!("../../../../docs/help/get-started.md"),
        }],
    ),
    (
        "Run a query",
        &[Guide {
            slug: "create-a-table",
            title: "Create a table and add your data",
            summary: "Build a table in a worksheet, add rows, and check them in the catalog.",
            source: include_str!("../../../../docs/help/create-a-table.md"),
        }, Guide {
            slug: "merge-rows",
            title: "Add or update rows in one statement",
            summary: "Fold a fresh set of rows into a table: update the matches, add the rest.",
            source: include_str!("../../../../docs/help/merge-rows.md"),
        }, Guide {
            slug: "build-a-query-in-steps",
            title: "Build a query step by step",
            summary: "Name each part of a long query, read the parts in order, and run it as one statement.",
            source: include_str!("../../../../docs/help/build-a-query-in-steps.md"),
        }, Guide {
            slug: "combine-two-tables",
            title: "Combine data from two tables",
            summary: "Line up rows from two tables on the column they share, and add up the result.",
            source: include_str!("../../../../docs/help/combine-two-tables.md"),
        }, Guide {
            slug: "rank-and-total-rows",
            title: "Rank rows and add totals inside a query",
            summary: "Number each row inside its group, put the group total on every row, and keep only the top row.",
            source: include_str!("../../../../docs/help/rank-and-total-rows.md"),
        }, Guide {
            slug: "filter-and-add-up-rows",
            title: "Filter rows and add them up",
            summary: "Keep the rows you want, fold them into groups, and keep only the groups that pass a test.",
            source: include_str!("../../../../docs/help/filter-and-add-up-rows.md"),
        }, Guide {
            slug: "check-snowflake-queries",
            title: "Check a Snowflake query in opensnow",
            summary: "Try examples for division, arrays, text, dates and random values.",
            source: include_str!("../../../../docs/help/check-snowflake-queries.md"),
        }, Guide {
            slug: "turn-on-ai-functions",
            title: "Turn on AI functions with your own provider",
            summary: "Connect and test a model, summarize five tickets and check the calls in History.",
            source: include_str!("../../../../docs/help/turn-on-ai-functions.md"),
        }],
    ),
    (
        "BI tools",
        &[Guide {
            slug: "connect-bi-tool",
            title: "Connect your BI tool",
            summary: "Use the PostgreSQL connection in your tool, browse the tables and check the cost.",
            source: include_str!("../../../../docs/help/connect-bi-tool.md"),
        }],
    ),
    (
        "AI agents",
        &[Guide {
            slug: "connect-your-ai-agent",
            title: "Connect your AI agent",
            summary: "Give an agent app the server address and a token, and see what it ran in History.",
            source: include_str!("../../../../docs/help/connect-your-ai-agent.md"),
        }],
    ),
    (
        "Worksheets",
        &[Guide {
            slug: "work-with-worksheets",
            title: "Save, find, and reuse your queries in worksheets",
            summary: "Find a table, run a query, save it, and load a past run back from History.",
            source: include_str!("../../../../docs/help/work-with-worksheets.md"),
        }, Guide {
            slug: "add-a-chart",
            title: "Add a chart to your results",
            summary: "Pick a chart type and fields, preview it, and save it with the worksheet.",
            source: include_str!("../../../../docs/help/add-a-chart.md"),
        }],
    ),
    (
        "Dashboards",
        &[Guide {
            slug: "build-a-dashboard",
            title: "Build a dashboard from your worksheets",
            summary: "Pin saved worksheets to one page and refresh every tile at once.",
            source: include_str!("../../../../docs/help/build-a-dashboard.md"),
        }],
    ),
    (
        "Define metrics",
        &[Guide {
            slug: "define-a-metric",
            title: "Define a metric and get it certified",
            summary: "Define a number once so every worksheet and agent uses it.",
            source: include_str!("../../../../docs/help/define-a-metric.md"),
        }],
    ),
    (
        "Share data",
        &[Guide {
            slug: "connect-shared-data",
            title: "Connect to data someone shared with you",
            summary: "Open a shared catalog, find a table and check the cost of a query.",
            source: include_str!("../../../../docs/help/connect-shared-data.md"),
        }],
    ),
    (
        "Read usage and costs",
        &[Guide {
            slug: "read-usage-and-costs",
            title: "See what your queries cost",
            summary: "Read the cost of one query, every run in History, and the workspace total.",
            source: include_str!("../../../../docs/help/read-usage-and-costs.md"),
        }],
    ),
    (
        "Accounts and settings",
        &[Guide {
            slug: "accounts-and-settings",
            title: "Your account and workspace settings",
            summary: "How you get an account, how to sign in and out, and who to ask when something stops.",
            source: include_str!("../../../../docs/help/accounts-and-settings.md"),
        }],
    ),
];
const NOTES: &str = include_str!("../../../../docs/help/release-notes.md");

macro_rules! images {
    ($($file:literal),*) => {
        &[$((concat!("images/", $file),
            include_bytes!(concat!("../../../../docs/help/images/", $file)) as &[u8])),*]
    };
}

const IMAGES: &[(&str, &[u8])] = images!(
    "start/01-sign-in.png",
    "start/02-empty.png",
    "start/03-first-query.png",
    "definitions/01-empty.png",
    "definitions/02-list.png",
    "definitions/03-new.png",
    "definitions/04-governed.png",
    "definitions/05-worksheet.png",
    "definitions/06-agent.png",
    "definitions/07-draft.png",
    "definitions/08-cap.png",
    "definitions/09-session-ended.png",
    "definitions/10-export.png",
    "shared/02-attach.png",
    "shared/03-catalog.png",
    "shared/05-worksheet.png",
    "ai/03-connect.png",
    "ai/04-enable.png",
    "ai/05-worksheet.png",
    "usage/01-worksheet-cost.png",
    "usage/02-history.png",
    "worksheets/01-catalog.png",
    "worksheets/02-results.png",
    "worksheets/03-saved.png",
    "charts/01-editor.png",
    "charts/02-chart.png",
    "charts/precision-note.png",
    "dashboards/01-list.png",
    "dashboards/02-dashboard.png",
    "dashboards/03-edit.png",
    "tables/01-worksheet.png",
    "tables/02-catalog.png",
    "merge/01-worksheet.png",
    "merge/02-catalog.png",
    "steps/01-worksheet.png",
    "steps/02-history.png",
    "joins/01-worksheet.png",
    "joins/02-catalog.png",
    "windows/01-worksheet.png",
    "windows/02-top-order.png",
    "filter/01-worksheet.png",
    "filter/02-grouped.png",
    "account/01-sign-in.png",
    "account/02-cost-cap.png",
    "bi/01-catalog.png",
    "bi/02-history.png",
    "agent/01-history.png",
    "agent/02-catalog.png"
);

fn wants_markdown(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("accept")
            && value.split(',').any(|item| {
                let mut parts = item.split(';').map(str::trim);
                parts.next().unwrap().eq_ignore_ascii_case("text/markdown")
                    && parts.all(|param| match param.split_once('=') {
                        Some((key, q)) if key.eq_ignore_ascii_case("q") => {
                            q.parse::<f32>().is_ok_and(|q| q > 0.0)
                        }
                        _ => true,
                    })
            })
    })
}

pub(super) fn get(path: &str, headers: &[(String, String)]) -> Response {
    if matches!(path, "/help" | "/help/") {
        return page("Help", &index());
    }
    let name = path.strip_prefix("/help/").unwrap();
    if let Some((_, bytes)) = IMAGES.iter().find(|(file, _)| *file == name) {
        return Response {
            status: 200,
            content_type: "image/png",
            body: (*bytes).into(),
        };
    }
    let slug = name.strip_suffix(".md").unwrap_or(name);
    let (title, source) = if slug == "release-notes" {
        ("Release notes", NOTES)
    } else if let Some(guide) = GROUPS
        .iter()
        .flat_map(|(_, guides)| *guides)
        .find(|g| g.slug == slug)
    {
        (guide.title, guide.source)
    } else {
        return json_response(404, json!({"error": "not found"}));
    };
    if slug != name || wants_markdown(headers) {
        return Response {
            status: 200,
            content_type: "text/markdown; charset=utf-8",
            body: source.as_bytes().into(),
        };
    }
    if slug == "release-notes" {
        page(title, &notes())
    } else {
        let mut body = String::from("<div class=layout><nav class=side aria-label=Guides>");
        for (group, guides) in GROUPS.iter().filter(|(_, guides)| !guides.is_empty()) {
            write!(body, "<h2>{group}</h2>").unwrap();
            for guide in *guides {
                let current = if slug == guide.slug {
                    "class=sel aria-current=page"
                } else {
                    ""
                };
                write!(
                    body,
                    r#"<a href="/help/{}" {current}>{}</a>"#,
                    guide.slug, guide.title
                )
                .unwrap();
            }
        }
        body.push_str("</nav><article class=article>");
        html::push_html(&mut body, Parser::new(source).map(web_links));
        body.push_str("</article></div>");
        page(title, &body)
    }
}

fn page(title: &str, body: &str) -> Response {
    let content = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title} · opensnow</title><style>{}</style></head><body>
<header class="topbar"><a class="logo" href="/"><span class="logo-mark">❄</span>opensnow</a>
<a class="navtab active" href="/help">Help</a><span class="spacer"></span>
<a href="/">← Back to opensnow</a></header>
<main class="wrap">{body}</main></body></html>"#,
        include_str!("help.css")
    );
    Response {
        status: 200,
        content_type: "text/html; charset=utf-8",
        body: content.into_bytes().into(),
    }
}

fn index() -> String {
    let mut body = String::from(
        r#"<h1>How can we help?</h1>
<p class="sub">Guides for the things people do in opensnow, in plain language.</p><div class="groups">"#,
    );
    for (group, guides) in GROUPS {
        write!(body, "<section class=card><h2>{group}</h2>").unwrap();
        if guides.is_empty() {
            body.push_str("<p>No guides yet.</p>");
        } else {
            body.push_str("<ul>");
            for guide in *guides {
                write!(
                    body,
                    r#"<li><a href="/help/{}">{}</a><p>{}</p></li>"#,
                    guide.slug, guide.title, guide.summary
                )
                .unwrap();
            }
            body.push_str("</ul>");
        }
        body.push_str("</section>");
    }
    body.push_str(r#"</div><div class="notes-link"><span><b>Release notes</b> · what changed, in plain language, newest first.</span>
<a href="/help/release-notes">Read the release notes →</a></div>"#);
    body
}

// Markdown links work in the repository. In HTML, prefer readable article
// pages and keep related repository docs outside the public listener.
fn web_links(mut event: Event<'_>) -> Event<'_> {
    if let Event::Start(Tag::Link(_, url, _)) = &mut event {
        if let Some(file) = url.strip_prefix("../") {
            *url = format!("https://github.com/tomesposito/opensnow/blob/main/docs/{file}").into();
        } else if let Some(slug) = url.strip_suffix(".md") {
            *url = format!("/help/{slug}").into();
        }
    }
    event
}

// Each level-two date starts a card. Keep headings, lists and text in Markdown.
fn notes() -> String {
    let mut body = String::new();
    let mut in_entry = false;
    let events = Parser::new(NOTES).map(web_links).flat_map(|event| {
        let prefix = match event {
            Event::Start(Tag::Heading(HeadingLevel::H2, ..)) => {
                let before = if in_entry {
                    "</section><section class=entry>"
                } else {
                    in_entry = true;
                    r#"<p class="sub">What changed in opensnow, in plain language. Newest first.</p><section class=entry>"#
                };
                Some(Event::Html(before.into()))
            }
            _ => None,
        };
        prefix.into_iter().chain(std::iter::once(event))
    });
    html::push_html(&mut body, events);
    if in_entry {
        body.push_str("</section>");
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::route;
    use std::{fs, path::Path};

    async fn request(path: &str, accept: &str) -> Response {
        route(None, "GET", path, &[("Accept".into(), accept.into())], &[]).await
    }

    async fn html(path: &str) -> String {
        let response = request(path, "text/html").await;
        assert_eq!(response.status, 200, "{path}");
        assert_eq!(response.content_type, "text/html; charset=utf-8");
        String::from_utf8(response.body.into_owned()).unwrap()
    }

    #[tokio::test]
    async fn public_pages_and_screenshots() {
        let index = html("/help").await;
        for (group, _) in GROUPS {
            assert!(index.contains(group));
        }
        let guide = html("/help/define-a-metric").await;
        assert!(guide.contains("<h1>Define a metric and get it certified</h1>"));
        assert!(guide.contains("Back to opensnow"));
        assert!(guide.contains("<ol>"));
        assert!(guide.contains("Last updated December 26, 2026"));
        assert!(guide.contains("src=\"images/definitions/02-list.png\""));
        let start = html("/help/get-started").await;
        assert!(start.contains("<h1>Sign in and run your first query</h1>"));
        assert!(start.contains("Last updated December 28, 2026"));
        assert_eq!(start.matches("src=\"images/start/").count(), 3);
        let shared = html("/help/connect-shared-data").await;
        assert_eq!(shared.matches("src=\"images/shared/").count(), 3);
        let ai = html("/help/turn-on-ai-functions").await;
        assert_eq!(ai.matches("src=\"images/ai/").count(), 3);
        assert!(ai.contains("ORDER BY id LIMIT 5"));
        let account = html("/help/accounts-and-settings").await;
        assert!(account.contains("<h1>Your account and workspace settings</h1>"));
        assert!(account.contains("Last updated December 28, 2026"));
        assert_eq!(account.matches("src=\"images/account/").count(), 2);
        let board = html("/help/build-a-dashboard").await;
        assert!(board.contains("<h1>Build a dashboard from your worksheets</h1>"));
        assert!(board.contains("Last updated December 31, 2026"));
        assert!(board.contains("at most 24 tiles"));
        assert!(board.contains("this tile did not run"));
        assert_eq!(board.matches("src=\"images/dashboards/").count(), 3);
        let sheets = html("/help/work-with-worksheets").await;
        assert!(sheets.contains("<h1>Save, find, and reuse your queries in worksheets</h1>"));
        assert!(sheets.contains("Last updated December 28, 2026"));
        assert_eq!(sheets.matches("src=\"images/worksheets/").count(), 3);
        let bi = html("/help/connect-bi-tool").await;
        assert!(bi.contains("<h1>Connect your BI tool</h1>"));
        assert!(bi.contains("Last updated December 30, 2026"));
        assert_eq!(bi.matches("src=\"images/bi/").count(), 2);
        let agent = html("/help/connect-your-ai-agent").await;
        assert!(agent.contains("<h1>Connect your AI agent</h1>"));
        assert!(agent.contains("Last updated December 28, 2026"));
        assert_eq!(agent.matches("src=\"images/agent/").count(), 2);
        let tables = html("/help/create-a-table").await;
        assert!(tables.contains("<h1>Create a table and add your data</h1>"));
        assert!(tables.contains("Last updated January 1, 2027"));
        assert_eq!(tables.matches("src=\"images/tables/").count(), 2);
        let merge = html("/help/merge-rows").await;
        assert!(merge.contains("<h1>Add or update rows in one statement</h1>"));
        assert!(merge.contains("Last updated January 1, 2027"));
        assert_eq!(merge.matches("src=\"images/merge/").count(), 2);
        let steps = html("/help/build-a-query-in-steps").await;
        assert!(steps.contains("<h1>Build a query step by step</h1>"));
        assert!(steps.contains("Last updated January 1, 2027"));
        assert!(steps.contains("WITH RECURSIVE"));
        assert_eq!(steps.matches("src=\"images/steps/").count(), 2);
        let joins = html("/help/combine-two-tables").await;
        assert!(joins.contains("<h1>Combine data from two tables</h1>"));
        assert!(joins.contains("Last updated January 1, 2027"));
        assert!(joins.contains("LEFT JOIN"));
        assert!(joins.contains("FULL OUTER JOIN"));
        assert_eq!(joins.matches("src=\"images/joins/").count(), 2);
        let windows = html("/help/rank-and-total-rows").await;
        assert!(windows.contains("<h1>Rank rows and add totals inside a query</h1>"));
        assert!(windows.contains("Last updated January 1, 2027"));
        assert!(windows.contains("ROW_NUMBER()"));
        assert!(windows.contains("QUALIFY"));
        assert_eq!(windows.matches("src=\"images/windows/").count(), 2);
        let filter = html("/help/filter-and-add-up-rows").await;
        assert!(filter.contains("<h1>Filter rows and add them up</h1>"));
        assert!(filter.contains("Last updated January 2, 2027"));
        assert!(filter.contains("GROUP BY customer"));
        assert!(filter.contains("HAVING SUM(total) &gt; 100"));
        assert_eq!(filter.matches("src=\"images/filter/").count(), 2);
        let chart = html("/help/add-a-chart").await;
        assert!(chart.contains("<h1>Add a chart to your results</h1>"));
        assert!(chart.contains("Last updated December 31, 2026"));
        assert_eq!(chart.matches("src=\"images/charts/").count(), 3);
        let pages = guide + &shared + &ai + &start + &account + &board + &sheets + &bi + &agent + &chart + &tables + &merge + &steps + &joins + &windows + &filter;
        for image in pages.split("src=\"").skip(1) {
            let url = image.split('"').next().unwrap();
            let response = request(&format!("/help/{url}"), "").await;
            assert_eq!(response.content_type, "image/png");
            assert!(response.body.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        let notes = html("/help/release-notes").await;
        assert!(notes.contains("December 28, 2026"));
        assert!(notes.contains("href=\"/help/turn-on-ai-functions\""));
        assert!(notes.contains("href=\"/help/check-snowflake-queries\""));
        assert!(notes.contains("December 26, 2026"));
        assert!(notes.contains("href=\"/help/define-a-metric\""));
        assert!(notes.contains("href=\"/help/connect-bi-tool\""));
        assert!(notes.contains("href=\"/help/connect-your-ai-agent\""));
        assert!(notes.contains("December 29, 2026"));
        assert!(notes.contains("href=\"/help/add-a-chart\""));
        assert!(notes.contains("href=\"/help\""));
    }

    #[tokio::test]
    async fn only_catalog_paths_are_public() {
        for path in [
            "/help/unknown",
            "/help/unknown.md",
            "/help/../",
            "/help/../WORKSHEETS-UI.md",
            "/help/%2e%2e%2fCargo.toml",
            "/help/images/",
            "/help/images/../release-notes",
            "/help//help/define-a-metric",
            "/api/tables",
        ] {
            assert_eq!(request(path, "text/markdown").await.status, 404, "{path}");
        }
    }

    #[tokio::test]
    async fn every_markdown_file_is_linked_and_served_verbatim() {
        let index = html("/help").await;
        let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/help");
        for entry in fs::read_dir(docs).unwrap() {
            let file = entry.unwrap().path();
            if file.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            let path = format!("/help/{}", file.file_stem().unwrap().to_str().unwrap());
            assert!(
                index.contains(&format!("href=\"{path}\"")),
                "orphan: {path}"
            );
            html(&path).await;
            for response in [
                request(&format!("{path}.md"), "").await,
                request(&path, "text/plain, Text/Markdown; charset=utf-8").await,
            ] {
                assert_eq!(response.status, 200);
                assert_eq!(response.content_type, "text/markdown; charset=utf-8");
                assert_eq!(response.body.as_ref(), fs::read(&file).unwrap());
            }
        }
    }
}
