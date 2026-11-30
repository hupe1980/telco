use super::*;
use crate::{SCHEMA, datev_format::Profile};
use std::sync::Arc;
use telco_service::{
    clock::TestClock,
    finance::{Draft, Leg as Side, Posting},
    testing::{TestDb, database},
};
use time::macros::date;

fn draft(key: &str) -> Draft {
    Draft {
        key: key.into(),
        kind: "invoice".into(),
        date: date!(2026 - 11 - 05),
        reference: key.into(),
        sha256: "a".repeat(64),
        postings: vec![
            Posting {
                account: "Assets:Bank".into(),
                side: Side::Debit,
                amount: "119.00".into(),
            },
            Posting {
                account: "Income:Telecommunication".into(),
                side: Side::Credit,
                amount: "100.00".into(),
            },
            Posting {
                account: "Liabilities:VAT:R19".into(),
                side: Side::Credit,
                amount: "19.00".into(),
            },
        ],
    }
}
async fn submit(app: &App, id: Uuid, digest: &str) -> Result<Value, Problem> {
    issue(
        State(app.clone()),
        Extension(Caller::development()),
        Id(id),
        Body(Issue {
            month: "2026-11".into(),
            preview_digest: digest.into(),
        }),
    )
    .await
    .map(|r| r.0)
}
async fn inspect(app: &App, month: &str) -> Result<Value, Problem> {
    preview(
        State(app.clone()),
        Params(Selection {
            month: month.into(),
        }),
    )
    .await
    .map(|r| r.0)
}

const JOURNAL: &str = "test.datev/books";

async fn setup(db: &TestDb) -> (sqlx::PgPool, App, tokio::task::JoinHandle<()>) {
    let (owner, pool) = db.service(&SCHEMA).await;
    let origin = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_url = format!("http://{}", origin.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        axum::serve(
            origin,
            Router::new().route(
                "/finance-close/{period}",
                get(|Path(period): Path<String>| async move {
                    Json(json!({"period":period,"pending":0}))
                }),
            ),
        )
        .await
        .unwrap();
    });

    ledger::setup(&db.url("accountingd_owner"), "accountingd_app", JOURNAL)
        .await
        .unwrap();
    let profile: Profile=serde_json::from_value(json!({
        "revision":"test-1","client":"10001","adviser":"12345",
        "fiscal_year_start_month":1,"account_length":4,"confirms_manual_tax":true,
        "accounts":{"Assets:Bank":"1200","Income:Telecommunication":"8400","Liabilities:VAT:R19":"1776"}
    })).unwrap();
    let app = App {
        pool,
        journal: Arc::new(
            ledger::open(&db.url("accountingd_app"), JOURNAL)
                .await
                .unwrap(),
        ),
        clock: Arc::new(TestClock::new(date!(2026 - 12 - 02))),
        iban: String::new(),
        datev: Some(Arc::new(profile)),
        close_peer: Some(Arc::new(ClosePeer {
            client: reqwest::Client::new(),
            origin: origin_url,
            token: "test-only".into(),
        })),
    };
    (owner, app, peer)
}

#[tokio::test]
async fn rollback_replay_concurrency_and_supplement_preserve_one_export_per_posting() {
    let Some(db) = database().await else { return };
    let (owner, mut app, peer) = setup(&db).await;
    assert_eq!(
        inspect(&app, "2027-01").await.unwrap_err().code(),
        "datev.month"
    );
    assert_eq!(inspect(&app, "2026-11").await.unwrap()["entries"], 0);
    let first = draft("opaque-one");
    sqlx::query("INSERT INTO postings(draft) VALUES ($1)")
        .bind(sqlx::types::Json(first))
        .execute(&owner)
        .await
        .unwrap();
    assert_eq!(
        inspect(&app, "2026-11").await.unwrap_err().code(),
        "datev.pending"
    );
    crate::flush(&app).await.unwrap();
    let p = inspect(&app, "2026-11").await.unwrap();
    let digest = p["preview_digest"].as_str().unwrap();
    let id = Uuid::now_v7();
    assert_eq!(p["entries"], 1);
    assert_eq!(p["rows"], 2);

    sqlx::raw_sql("CREATE FUNCTION fail_file() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'test interruption'; END $$; CREATE TRIGGER pause_file BEFORE INSERT ON finance_files FOR EACH STATEMENT EXECUTE FUNCTION fail_file()")
        .execute(&owner).await.unwrap();
    assert!(submit(&app, id, digest).await.is_err());
    assert_eq!(
        receipt(State(app.clone()), Id(id))
            .await
            .unwrap_err()
            .status(),
        StatusCode::NOT_FOUND
    );
    sqlx::query("DROP TRIGGER pause_file ON finance_files")
        .execute(&owner)
        .await
        .unwrap();
    let (a, b) = tokio::join!(submit(&app, id, digest), submit(&app, id, digest));
    let receipt1 = a.unwrap();
    assert_eq!(receipt1, b.unwrap());
    assert_eq!(receipt1["files"], p["files"]);
    assert_eq!(
        submit(&app, Uuid::now_v7(), digest)
            .await
            .unwrap_err()
            .code(),
        "datev.stale"
    );

    supplement(&mut app).await;
    peer.abort();
    let _ = peer.await;
    assert_eq!(
        inspect(&app, "2026-11").await.unwrap_err().code(),
        "datev.peer-unavailable"
    );
    app.close_peer = None;
    app.datev = None;
    app.journal = Arc::new(
        ledger::open(&db.url("accountingd_app"), JOURNAL)
            .await
            .unwrap(),
    );
    assert_eq!(submit(&app, id, digest).await.unwrap(), receipt1);
    assert_eq!(
        receipt(State(app.clone()), Id(id)).await.unwrap().0,
        receipt1
    );
    assert_eq!(
        submit(&app, id, &"0".repeat(64)).await.unwrap_err().code(),
        "datev.conflict"
    );
    assert!(
        sqlx::query("DELETE FROM finance_claims")
            .execute(&app.pool)
            .await
            .is_err()
    );
    let file_count: i64 = sqlx::query_scalar("SELECT count(*) FROM finance_files")
        .fetch_one(&app.pool)
        .await
        .unwrap();
    assert_eq!(file_count, 2);
    drop(app);
    owner.close().await;
    db.drop().await;
}

/// The period index returns exactly the entry rows the verifiable period export emits.
async fn bookings_match_the_period_export(journal: &ledger::Handle, period: &str) {
    use doubleentry::export::{ExportRow, ExportScope};
    let head = journal.head().await.unwrap();
    let mut exported = Vec::new();
    let mut pages = journal
        .export(ExportScope::period(period), Some(head))
        .await
        .unwrap();
    while let Some(rows) = pages.next_page(500).await.unwrap() {
        exported.extend(rows.into_iter().filter(|row| {
            matches!(
                row,
                ExportRow::Entry(_)
                    | ExportRow::Posting(_)
                    | ExportRow::Pair(_)
                    | ExportRow::Document(_)
                    | ExportRow::Rate(_)
            )
        }));
    }
    let mut indexed = Vec::new();
    let mut pages = journal.bookings(period, Some(head)).await.unwrap();
    while let Some(bookings) = pages.next_page(1).await.unwrap() {
        indexed.extend(
            bookings
                .into_iter()
                .flat_map(doubleentry::export::Booking::into_rows),
        );
    }
    assert!(exported.len() > 2);
    assert_eq!(indexed, exported);
}

async fn supplement(app: &mut App) {
    ledger::post(&app.journal, &draft("opaque-two"))
        .await
        .unwrap();
    let supplemental = inspect(app, "2026-11").await.unwrap();
    let fresh = supplemental["preview_digest"].as_str().unwrap();
    assert_eq!(supplemental["entries"], 1);
    let mut changed = app.datev.as_deref().unwrap().clone();
    changed.revision = "test-2".into();
    app.datev = Some(Arc::new(changed));
    assert_eq!(
        submit(app, Uuid::now_v7(), fresh).await.unwrap_err().code(),
        "datev.stale"
    );
    let fresh = inspect(app, "2026-11").await.unwrap();
    let (a, b) = tokio::join!(
        submit(
            app,
            Uuid::now_v7(),
            fresh["preview_digest"].as_str().unwrap()
        ),
        submit(
            app,
            Uuid::now_v7(),
            fresh["preview_digest"].as_str().unwrap()
        )
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(a.err().or_else(|| b.err()).unwrap().code(), "datev.stale");
    let empty = inspect(app, "2026-11").await.unwrap();
    assert_eq!(empty["entries"], 0);
    bookings_match_the_period_export(&app.journal, "2026-11").await;
    assert_eq!(
        submit(
            app,
            Uuid::now_v7(),
            empty["preview_digest"].as_str().unwrap()
        )
        .await
        .unwrap_err()
        .code(),
        "datev.empty"
    );
}

#[tokio::test]
async fn opening_credit_and_prepaid_share_the_fiscal_month_and_tax_blocker() {
    let Some(db) = database().await else { return };
    let (owner, mut app, peer) = setup(&db).await;
    let mut credit = draft("opaque-credit");
    credit.kind = "credit-note".into();
    for leg in &mut credit.postings {
        leg.side = match leg.side {
            Side::Debit => Side::Credit,
            Side::Credit => Side::Debit,
        };
    }
    ledger::post(&app.journal, &credit).await.unwrap();
    for (key, from, to, amount) in [
        (
            "opening-balance",
            "Assets:Bank",
            "Equity:OpeningBalances",
            "1.53",
        ),
        (
            "prepaid-usage",
            "Liabilities:Prepaid",
            "Income:PrepaidUsage",
            "0.99",
        ),
    ] {
        let mut cmd = draft(key);
        cmd.kind = key.into();
        cmd.postings = vec![
            Posting {
                account: from.into(),
                side: Side::Debit,
                amount: amount.into(),
            },
            Posting {
                account: to.into(),
                side: Side::Credit,
                amount: amount.into(),
            },
        ];
        ledger::post(&app.journal, &cmd).await.unwrap();
    }
    assert_eq!(
        inspect(&app, "2026-11").await.unwrap_err().code(),
        "datev.mapping"
    );
    let mut configured = app.datev.as_deref().unwrap().clone();
    configured.accounts.extend([
        ("Equity:OpeningBalances".into(), "9000".into()),
        ("Liabilities:Prepaid".into(), "1700".into()),
        ("Income:PrepaidUsage".into(), "8001".into()),
    ]);
    app.datev = Some(Arc::new(configured.clone()));
    assert_eq!(
        inspect(&app, "2026-11").await.unwrap_err().code(),
        "datev.tax"
    );
    configured.approves_gross_prepaid = true;
    app.datev = Some(Arc::new(configured));
    let report = inspect(&app, "2026-11").await.unwrap();
    assert_eq!(report["entries"], 3);
    assert_eq!(report["rows"], 4);
    assert_eq!(
        report["controls"],
        json!({
            "1200":{"credit_cents":"11900","debit_cents":"153"},
            "1776":{"credit_cents":"0","debit_cents":"1900"},
            "8400":{"credit_cents":"0","debit_cents":"10000"},
            "9000":{"credit_cents":"153","debit_cents":"0"},
            "1700":{"credit_cents":"0","debit_cents":"99"},
            "8001":{"credit_cents":"99","debit_cents":"0"}
        })
    );
    peer.abort();
    drop(app);
    owner.close().await;
    db.drop().await;
}

mod register_tests;
