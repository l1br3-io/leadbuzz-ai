//! API tests of the leads: the inbox as a list, its filter, its search, and
//! its pages; a lead's card; the status change; and the notes.

mod common;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::{OWN_ORIGIN, signed_in, state};
use leadbuzz::leads::intake::{InboundLead, Ingested, Source, ingest};
use leadbuzz::leads::timeline::{Author, CARD_OPEN, add_note};
use leadbuzz::router;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use tower::ServiceExt;
use uuid::Uuid;

const BAD_STATUS: &str = "status is one of new, contacted, qualified, won, lost";
const BAD_LIMIT: &str = "limit is a whole number from 1 to 100";
const BAD_CURSOR: &str = "the cursor is not one the app issued";
const BAD_BODY: &str = "a note has 1 to 2000 characters";

/// The counts of a seller with no leads.
fn no_counts() -> Value {
    json!({
        "new": 0,
        "contacted": 0,
        "qualified": 0,
        "won": 0,
        "lost": 0,
    })
}

/// A lead of `seller`'s, made the one way there is, from the web form.
async fn a_lead(pool: &PgPool, seller: Uuid, name: &str, phone: &str) -> Uuid {
    let mut tx = pool.begin().await.expect("a transaction");
    let ingested = ingest(
        &mut tx,
        InboundLead {
            seller_id: seller,
            name: name.to_owned(),
            phone: phone.to_owned(),
            message: "Is it still available?".to_owned(),
            source: Source::WebForm,
            campaign: None,
            external_id: None,
        },
    )
    .await
    .expect("the lead is ingested");
    tx.commit().await.expect("the transaction commits");

    match ingested {
        Ingested::Created { lead_id } => lead_id,
        other => panic!("a new lead is created, not {other:?}"),
    }
}

/// The lead's arrival, moved back by `minutes` so that a test fixes the order.
async fn arrived_minutes_ago(pool: &PgPool, lead: Uuid, minutes: i32) {
    sqlx::query(
        "UPDATE leads SET created_at = now() - ($1::int * interval '1 minute') WHERE id = $2",
    )
    .bind(minutes)
    .bind(lead)
    .execute(pool)
    .await
    .expect("the arrival is moved back");
}

/// A lead that arrived `minutes` ago.
async fn a_lead_minutes_ago(
    pool: &PgPool,
    seller: Uuid,
    name: &str,
    phone: &str,
    minutes: i32,
) -> Uuid {
    let lead = a_lead(pool, seller, name, phone).await;
    arrived_minutes_ago(pool, lead, minutes).await;
    lead
}

/// The lead's status, set straight in the database.
async fn the_status_is(pool: &PgPool, lead: Uuid, status: &'static str) {
    sqlx::query("UPDATE leads SET status = $1 WHERE id = $2")
        .bind(status)
        .bind(lead)
        .execute(pool)
        .await
        .expect("the status is set");
}

/// `GET /api/leads{query}` with the session's cookie.
fn list(cookie: &str, query: &str) -> Request<Body> {
    Request::builder()
        .uri(format!("/api/leads{query}"))
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("build request")
}

async fn read_json(response: Response) -> Value {
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("read body");
    serde_json::from_slice(&bytes).expect("a json body")
}

/// The page `query` asks for, as `cookie`'s seller: its status is 200.
async fn the_page(pool: &PgPool, cookie: &str, query: &str) -> Value {
    let response = router(state(pool, "development"))
        .oneshot(list(cookie, query))
        .await
        .expect("the app responds");
    assert_eq!(response.status(), StatusCode::OK, "{query}");
    read_json(response).await
}

/// The ids of the leads a page lists, in its order.
fn listed(page: &Value) -> Vec<String> {
    page["leads"]
        .as_array()
        .expect("a list of leads")
        .iter()
        .map(|lead| lead["id"].as_str().expect("an id").to_owned())
        .collect()
}

async fn expect_422(response: Response, message: &str, context: &str) {
    assert_eq!(
        response.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "{context}"
    );
    let body = read_json(response).await;
    assert_eq!(body["error"]["code"], "validation_error", "{context}");
    assert_eq!(body["error"]["message"], message, "{context}");
}

// The list.

#[sqlx::test]
async fn a_page_lists_the_callers_leads_newest_first(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let (bob_cookie, bob) = signed_in(&pool, "bob@example.com").await;
    let grace = a_lead_minutes_ago(&pool, ada.id, "Grace Hopper", "+6591234567", 2).await;
    let alan = a_lead_minutes_ago(&pool, ada.id, "Alan Turing", "+447700900123", 1).await;
    let margaret = a_lead(&pool, ada.id, "Margaret Hamilton", "+16505550123").await;
    let edsger = a_lead(&pool, bob.id, "Edsger Dijkstra", "+31201234567").await;

    let page = the_page(&pool, &cookie, "").await;

    assert_eq!(
        listed(&page),
        [margaret.to_string(), alan.to_string(), grace.to_string()],
        "the caller's leads, newest first"
    );
    let first = &page["leads"][0];
    assert_eq!(
        first,
        &json!({
            "id": margaret.to_string(),
            "name": "Margaret Hamilton",
            "phone": "+16505550123",
            "source": "web_form",
            "campaign": null,
            "status": "new",
            "created_at": first["created_at"],
        })
    );
    assert!(first["created_at"].is_string(), "{first}");
    assert_eq!(
        page["next_cursor"],
        Value::Null,
        "the page holds every lead"
    );

    let bobs = the_page(&pool, &bob_cookie, "").await;
    assert_eq!(
        listed(&bobs),
        [edsger.to_string()],
        "another seller's leads stay theirs"
    );
}

#[sqlx::test]
async fn a_seller_with_no_leads_gets_an_empty_page(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, "ada@example.com").await;

    let page = the_page(&pool, &cookie, "").await;

    assert_eq!(
        page,
        json!({ "leads": [], "next_cursor": null, "counts": no_counts() })
    );
}

#[sqlx::test]
async fn an_unknown_status_answers_422(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, "ada@example.com").await;

    for query in ["?status=pending", "?status=New", "?status="] {
        let response = router(state(&pool, "development"))
            .oneshot(list(&cookie, query))
            .await
            .expect("the app responds");
        expect_422(response, BAD_STATUS, query).await;
    }
}

#[sqlx::test]
async fn a_limit_outside_one_to_one_hundred_answers_422(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, "ada@example.com").await;

    for query in [
        "?limit=101",
        "?limit=0",
        "?limit=-1",
        "?limit=abc",
        "?limit=1.5",
    ] {
        let response = router(state(&pool, "development"))
            .oneshot(list(&cookie, query))
            .await
            .expect("the app responds");
        expect_422(response, BAD_LIMIT, query).await;
    }

    let page = the_page(&pool, &cookie, "?limit=100").await;
    assert_eq!(page["leads"], json!([]), "one hundred is within the limit");
}

#[sqlx::test]
async fn status_filters_the_leads_and_never_the_counts(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let (_, bob) = signed_in(&pool, "bob@example.com").await;
    let grace = a_lead_minutes_ago(&pool, ada.id, "Grace Hopper", "+6591234567", 4).await;
    let alan = a_lead_minutes_ago(&pool, ada.id, "Alan Turing", "+447700900123", 3).await;
    let margaret = a_lead_minutes_ago(&pool, ada.id, "Margaret Hamilton", "+16505550123", 2).await;
    let edsger = a_lead_minutes_ago(&pool, ada.id, "Edsger Dijkstra", "+31201234567", 1).await;
    let donald = a_lead(&pool, ada.id, "Donald Knuth", "+14155550134").await;
    the_status_is(&pool, edsger, "won").await;
    the_status_is(&pool, donald, "contacted").await;
    a_lead(&pool, bob.id, "Barbara Liskov", "+12125550188").await;

    let counts = json!({
        "new": 3,
        "contacted": 1,
        "qualified": 0,
        "won": 1,
        "lost": 0,
    });
    for (query, expected) in [
        ("", vec![donald, edsger, margaret, alan, grace]),
        ("?status=new", vec![margaret, alan, grace]),
        ("?status=contacted", vec![donald]),
        ("?status=won", vec![edsger]),
        ("?status=qualified", vec![]),
        ("?status=lost", vec![]),
    ] {
        let page = the_page(&pool, &cookie, query).await;
        let expected: Vec<String> = expected.into_iter().map(|id| id.to_string()).collect();
        assert_eq!(listed(&page), expected, "{query}");
        assert_eq!(
            page["counts"], counts,
            "{query}: the counts are never filtered"
        );
    }
}

#[sqlx::test]
async fn search_finds_a_lead_by_part_of_its_name_in_any_case(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let grace = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;
    let alan = a_lead(&pool, ada.id, "Alan Turing", "+447700900123").await;
    let margaret = a_lead(&pool, ada.id, "Margaret Hamilton", "+16505550123").await;

    for (q, expected) in [
        ("hop", vec![grace]),
        ("HOP", vec![grace]),
        ("an+tu", vec![alan]),
        ("ham", vec![margaret]),
        ("nobody", vec![]),
    ] {
        let page = the_page(&pool, &cookie, &format!("?q={q}")).await;
        let expected: Vec<String> = expected.into_iter().map(|id| id.to_string()).collect();
        assert_eq!(listed(&page), expected, "q={q}");
    }
}

#[sqlx::test]
async fn search_finds_a_lead_by_its_phone_digits_however_they_are_typed(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let grace = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;
    a_lead(&pool, ada.id, "Alan Turing", "+447700900123").await;
    a_lead(&pool, ada.id, "Margaret Hamilton", "+16505550123").await;

    // A space in a query is sent as `+`, the form encoding's way.
    for (q, expected) in [
        ("?q=+65+9123", vec![grace]),
        ("?q=91234567", vec![grace]),
        ("?q=65+9123+4567", vec![grace]),
        ("?q=%2B6591234567", vec![grace]),
        ("?q=999", vec![]),
    ] {
        let page = the_page(&pool, &cookie, q).await;
        let expected: Vec<String> = expected.into_iter().map(|id| id.to_string()).collect();
        assert_eq!(listed(&page), expected, "{q}");
    }
}

#[sqlx::test]
async fn a_percent_or_an_underscore_matches_only_itself(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let ready = a_lead(&pool, ada.id, "100% ready", "+6591230001").await;
    let underscore = a_lead(&pool, ada.id, "under_score", "+6591230002").await;
    a_lead(&pool, ada.id, "plainly", "+6591230003").await;

    for (q, expected) in [
        ("%25", vec![ready]),
        ("%5F", vec![underscore]),
        ("100%25", vec![ready]),
        ("der%5Fsc", vec![underscore]),
    ] {
        let page = the_page(&pool, &cookie, &format!("?q={q}")).await;
        let expected: Vec<String> = expected.into_iter().map(|id| id.to_string()).collect();
        assert_eq!(listed(&page), expected, "q={q}");
    }
}

#[sqlx::test]
async fn a_lead_that_arrives_between_two_pages_shifts_nothing(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let grace = a_lead_minutes_ago(&pool, ada.id, "Grace Hopper", "+6591234567", 3).await;
    let alan = a_lead_minutes_ago(&pool, ada.id, "Alan Turing", "+447700900123", 2).await;
    let margaret = a_lead_minutes_ago(&pool, ada.id, "Margaret Hamilton", "+16505550123", 1).await;

    let first = the_page(&pool, &cookie, "?limit=2").await;
    assert_eq!(
        listed(&first),
        [margaret.to_string(), alan.to_string()],
        "the two newest"
    );
    let cursor = first["next_cursor"].as_str().expect("a cursor to the rest");

    let late = a_lead(&pool, ada.id, "Late Arrival", "+6598765432").await;

    let second = the_page(&pool, &cookie, &format!("?limit=2&cursor={cursor}")).await;
    assert_eq!(
        listed(&second),
        [grace.to_string()],
        "the rest, and none of the new"
    );
    assert_eq!(second["next_cursor"], Value::Null, "the list is at its end");

    let again = the_page(&pool, &cookie, "?limit=2").await;
    assert_eq!(
        listed(&again),
        [late.to_string(), margaret.to_string()],
        "a new page starts from the newest"
    );
}

#[sqlx::test]
async fn a_cursor_the_app_did_not_issue_answers_422(pool: PgPool) {
    let (cookie, _) = signed_in(&pool, "ada@example.com").await;

    for cursor in ["abc", "", &URL_SAFE_NO_PAD.encode("not a position")] {
        let response = router(state(&pool, "development"))
            .oneshot(list(&cookie, &format!("?cursor={cursor}")))
            .await
            .expect("the app responds");
        expect_422(response, BAD_CURSOR, "a cursor the app did not issue").await;
    }
}

#[sqlx::test]
async fn the_list_answers_401_without_a_session(pool: PgPool) {
    let response = router(state(&pool, "development"))
        .oneshot(list("", ""))
        .await
        .expect("the app responds");

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let body = read_json(response).await;
    assert_eq!(body["error"]["code"], "unauthorized");
}

// The card.

/// A lead with a campaign tag, made from the web form.
async fn a_lead_in_campaign(pool: &PgPool, seller: Uuid, campaign: &str) -> Uuid {
    let mut tx = pool.begin().await.expect("a transaction");
    let ingested = ingest(
        &mut tx,
        InboundLead {
            seller_id: seller,
            name: "Grace Hopper".to_owned(),
            phone: "+6591234567".to_owned(),
            message: "Is it still available?".to_owned(),
            source: Source::WebForm,
            campaign: Some(campaign.to_owned()),
            external_id: None,
        },
    )
    .await
    .expect("the lead is ingested");
    tx.commit().await.expect("the transaction commits");

    match ingested {
        Ingested::Created { lead_id } => lead_id,
        other => panic!("a new lead is created, not {other:?}"),
    }
}

/// A status change, written straight into the lead's timeline. Returns its id.
async fn a_status_change(pool: &PgPool, lead: Uuid, from: &'static str, to: &'static str) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO lead_status_events (id, lead_id, from_status, to_status)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(lead)
    .bind(from)
    .bind(to)
    .execute(pool)
    .await
    .expect("a status change is written");
    id
}

/// A note on a lead, by `author`, the one way a note is written: its id.
async fn a_note(pool: &PgPool, lead: Uuid, author: Author, body: &str) -> Uuid {
    let mut conn = pool.acquire().await.expect("a connection");
    add_note(&mut conn, lead, author, body)
        .await
        .expect("a note is written")
        .id
}

/// The status change's time, moved back by `minutes`.
async fn the_change_was(pool: &PgPool, event: Uuid, minutes: i32) {
    sqlx::query(
        "UPDATE lead_status_events
         SET changed_at = now() - ($1::int * interval '1 minute')
         WHERE id = $2",
    )
    .bind(minutes)
    .bind(event)
    .execute(pool)
    .await
    .expect("the change is moved back");
}

/// The note's time, moved back by `minutes`.
async fn the_note_was(pool: &PgPool, note: Uuid, minutes: i32) {
    sqlx::query(
        "UPDATE lead_notes SET created_at = now() - ($1::int * interval '1 minute')
         WHERE id = $2",
    )
    .bind(minutes)
    .bind(note)
    .execute(pool)
    .await
    .expect("the note is moved back");
}

/// `GET /api/leads/{id}` with the session's cookie.
fn card(cookie: &str, id: &str) -> Request<Body> {
    Request::builder()
        .uri(format!("/api/leads/{id}"))
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("build request")
}

/// What `GET /api/leads/{id}` answers, as `cookie`'s seller.
async fn the_card(pool: &PgPool, cookie: &str, id: &str) -> Response {
    router(state(pool, "development"))
        .oneshot(card(cookie, id))
        .await
        .expect("the app responds")
}

#[sqlx::test]
async fn a_card_shows_the_lead_and_what_happened_to_it_in_time_order(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let lead = a_lead_in_campaign(&pool, ada.id, "launch-offer").await;
    arrived_minutes_ago(&pool, lead, 10).await;

    // Written events first and notes second, and not in the order they had.
    let to_contacted = a_status_change(&pool, lead, "new", "contacted").await;
    let to_qualified = a_status_change(&pool, lead, "contacted", "qualified").await;
    let called = a_note(&pool, lead, Author::Seller, "Called back, no answer.").await;
    let again = a_note(&pool, lead, Author::System, "Is it still available?").await;
    the_change_was(&pool, to_contacted, 8).await;
    the_note_was(&pool, called, 6).await;
    the_note_was(&pool, again, 4).await;
    the_change_was(&pool, to_qualified, 2).await;
    sqlx::query("UPDATE leads SET status = 'qualified' WHERE id = $1")
        .bind(lead)
        .execute(&pool)
        .await
        .expect("the lead's status follows its last change");

    let response = the_card(&pool, &cookie, &lead.to_string()).await;

    assert_eq!(response.status(), StatusCode::OK);
    let body = read_json(response).await;
    let at = |i: usize| body["timeline"][i]["at"].clone();
    assert_eq!(
        body,
        json!({
            "id": lead.to_string(),
            "name": "Grace Hopper",
            "phone": "+6591234567",
            "source": "web_form",
            "campaign": "launch-offer",
            "status": "qualified",
            "created_at": body["created_at"],
            "message": "Is it still available?",
            "updated_at": body["updated_at"],
            "timeline": [
                { "kind": "arrived", "at": body["created_at"], "source": "web_form", "campaign": "launch-offer" },
                { "kind": "status", "at": at(1), "from": "new", "to": "contacted" },
                { "kind": "note", "id": called.to_string(), "at": at(2), "author": "seller",
                  "body": "Called back, no answer.", "updated_at": body["timeline"][2]["updated_at"] },
                { "kind": "note", "id": again.to_string(), "at": at(3), "author": "system",
                  "body": "Is it still available?", "updated_at": body["timeline"][3]["updated_at"] },
                { "kind": "status", "at": at(4), "from": "contacted", "to": "qualified" },
            ],
        })
    );
    for i in 1..5 {
        assert!(
            body["timeline"][i - 1]["at"].as_str() <= body["timeline"][i]["at"].as_str(),
            "the timeline is in time order: {}",
            body["timeline"]
        );
    }
}

#[sqlx::test]
async fn a_card_of_a_lead_with_nothing_on_it_yet_is_the_arrival_alone(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let lead = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;

    let response = the_card(&pool, &cookie, &lead.to_string()).await;

    assert_eq!(response.status(), StatusCode::OK);
    let body = read_json(response).await;
    assert_eq!(
        body["timeline"],
        json!([{ "kind": "arrived", "at": body["created_at"], "source": "web_form", "campaign": null }])
    );
    assert_eq!(body["status"], "new");
}

#[sqlx::test]
async fn a_note_at_the_arrival_s_time_comes_after_the_arrival(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let lead = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;
    let note = a_note(&pool, lead, Author::Seller, "Called back, no answer.").await;
    // What a note written in the lead's own transaction would have: one `now()`.
    sqlx::query(
        "UPDATE lead_notes
         SET created_at = (SELECT created_at FROM leads WHERE id = $1)
         WHERE id = $2",
    )
    .bind(lead)
    .bind(note)
    .execute(&pool)
    .await
    .expect("the note is moved to the arrival's time");

    let response = the_card(&pool, &cookie, &lead.to_string()).await;

    assert_eq!(response.status(), StatusCode::OK);
    let body = read_json(response).await;
    let kinds: Vec<&str> = body["timeline"]
        .as_array()
        .expect("a timeline")
        .iter()
        .map(|entry| entry["kind"].as_str().expect("a kind"))
        .collect();
    assert_eq!(kinds, ["arrived", "note"]);
}

#[sqlx::test]
async fn another_seller_s_lead_answers_404_on_the_card(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let (_, bob) = signed_in(&pool, "bob@example.com").await;
    let bobs = a_lead(&pool, bob.id, "Edsger Dijkstra", "+31201234567").await;
    a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;

    for id in [
        bobs.to_string(),
        Uuid::now_v7().to_string(),
        "not-a-lead".to_owned(),
    ] {
        let response = the_card(&pool, &cookie, &id).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{id}");
        let body = read_json(response).await;
        assert_eq!(body["error"]["code"], "not_found", "{id}");
    }
}

#[sqlx::test]
async fn the_card_answers_401_without_a_session(pool: PgPool) {
    let response = the_card(&pool, "", &Uuid::now_v7().to_string()).await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

// The status change.

/// `PATCH /api/leads/{id}` with `body`, as the browser sends it.
fn set_status(cookie: Option<&str>, id: &str, body: &str) -> Request<Body> {
    change("PATCH", cookie, &format!("/{id}"), Some(body))
}

/// What `PATCH /api/leads/{id}` with `body` answers.
async fn the_status_change(pool: &PgPool, cookie: Option<&str>, id: &str, body: &str) -> Response {
    answered(pool, set_status(cookie, id, body)).await
}

/// The lead's status, read from the database.
async fn status_of(pool: &PgPool, lead: Uuid) -> String {
    sqlx::query_scalar("SELECT status FROM leads WHERE id = $1")
        .bind(lead)
        .fetch_one(pool)
        .await
        .expect("the status is read")
}

/// The lead's status events, oldest first, each as `from>to`.
async fn the_changes(pool: &PgPool, lead: Uuid) -> Vec<String> {
    let events = sqlx::query(
        "SELECT from_status, to_status FROM lead_status_events
         WHERE lead_id = $1
         ORDER BY changed_at, id",
    )
    .bind(lead)
    .fetch_all(pool)
    .await
    .expect("the events are read");
    events
        .iter()
        .map(|event| {
            let from: Option<String> = event.get("from_status");
            let to: String = event.get("to_status");
            format!("{}>{to}", from.unwrap_or_else(|| "nothing".to_owned()))
        })
        .collect()
}

/// Whether the lead's `updated_at` has moved past its `created_at`. The two
/// start equal: a lead is made in one transaction, and one `now()`.
async fn the_card_was_touched(pool: &PgPool, lead: Uuid) -> bool {
    sqlx::query_scalar("SELECT updated_at > created_at FROM leads WHERE id = $1")
        .bind(lead)
        .fetch_one(pool)
        .await
        .expect("the answer is read")
}

/// The body that asks for `status`.
fn asking_for(status: &str) -> String {
    format!(r#"{{"status":"{status}"}}"#)
}

#[sqlx::test]
async fn a_change_writes_one_event_with_its_from_and_to_and_answers_204(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let lead = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;

    let response = the_status_change(
        &pool,
        Some(&cookie),
        &lead.to_string(),
        &asking_for("contacted"),
    )
    .await;

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(status_of(&pool, lead).await, "contacted");
    assert_eq!(the_changes(&pool, lead).await, ["new>contacted"]);
    assert!(
        the_card_was_touched(&pool, lead).await,
        "the card changed, and its `updated_at` says so"
    );
    let response = the_card(&pool, &cookie, &lead.to_string()).await;
    let card = read_json(response).await;
    assert_eq!(card["status"], "contacted");
    let at = card["timeline"][1]["at"].clone();
    assert_eq!(
        card["timeline"][1],
        json!({ "kind": "status", "at": at, "from": "new", "to": "contacted" })
    );
}

#[sqlx::test]
async fn the_status_the_lead_already_has_writes_nothing_and_answers_204(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let lead = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;

    for status in ["new", "contacted", "qualified", "won", "lost"] {
        the_status_is(&pool, lead, status).await;
        let response =
            the_status_change(&pool, Some(&cookie), &lead.to_string(), &asking_for(status)).await;

        assert_eq!(response.status(), StatusCode::NO_CONTENT, "{status}");
        assert_eq!(status_of(&pool, lead).await, status);
        assert_eq!(
            the_changes(&pool, lead).await,
            Vec::<String>::new(),
            "{status}"
        );
        assert!(
            !the_card_was_touched(&pool, lead).await,
            "{status}: nothing was written"
        );
    }
}

#[sqlx::test]
async fn every_one_of_the_twenty_changes_is_accepted(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let lead = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;
    let mut expected = Vec::new();

    for from in ["new", "contacted", "qualified", "won", "lost"] {
        for to in ["new", "contacted", "qualified", "won", "lost"] {
            if from == to {
                continue;
            }
            the_status_is(&pool, lead, from).await;
            let response =
                the_status_change(&pool, Some(&cookie), &lead.to_string(), &asking_for(to)).await;

            assert_eq!(response.status(), StatusCode::NO_CONTENT, "{from} to {to}");
            assert_eq!(status_of(&pool, lead).await, to, "{from} to {to}");
            expected.push(format!("{from}>{to}"));
            assert_eq!(
                the_changes(&pool, lead).await,
                expected,
                "{from} to {to}: one event more, and only one"
            );
        }
    }
    assert_eq!(expected.len(), 20);
}

#[sqlx::test]
async fn an_unknown_status_on_the_change_answers_422(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let lead = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;

    for body in [
        r#"{"status":"pending"}"#,
        r#"{"status":"NEW"}"#,
        r#"{}"#,
        r#"{"status":3}"#,
        r#"not json"#,
    ] {
        let response = the_status_change(&pool, Some(&cookie), &lead.to_string(), body).await;

        expect_422(response, BAD_STATUS, body).await;
    }
    assert_eq!(status_of(&pool, lead).await, "new");
    assert_eq!(the_changes(&pool, lead).await, Vec::<String>::new());
}

#[sqlx::test]
async fn another_seller_s_lead_answers_404_on_the_status_change(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let (_, bob) = signed_in(&pool, "bob@example.com").await;
    let bobs = a_lead(&pool, bob.id, "Edsger Dijkstra", "+31201234567").await;
    a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;

    for id in [
        bobs.to_string(),
        Uuid::now_v7().to_string(),
        "not-a-lead".to_owned(),
    ] {
        let response = the_status_change(&pool, Some(&cookie), &id, &asking_for("won")).await;

        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{id}");
        let body = read_json(response).await;
        assert_eq!(body["error"]["code"], "not_found", "{id}");
    }
    assert_eq!(
        status_of(&pool, bobs).await,
        "new",
        "another seller's lead is left alone"
    );
    assert_eq!(the_changes(&pool, bobs).await, Vec::<String>::new());
}

#[sqlx::test]
async fn a_closed_card_is_not_reopened_while_its_person_has_an_open_card(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let first = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;
    the_status_change(
        &pool,
        Some(&cookie),
        &first.to_string(),
        &asking_for("lost"),
    )
    .await;
    // The same person wrote again once their card was closed: a new card.
    let second = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;
    assert_ne!(first, second);

    let response =
        the_status_change(&pool, Some(&cookie), &first.to_string(), &asking_for("new")).await;

    expect_422(response, CARD_OPEN, "the old card stays closed").await;
    assert_eq!(status_of(&pool, first).await, "lost");
    assert_eq!(the_changes(&pool, first).await, ["new>lost"]);
    assert_eq!(status_of(&pool, second).await, "new");
}

#[sqlx::test]
async fn the_status_change_answers_401_without_a_session(pool: PgPool) {
    let response =
        the_status_change(&pool, None, &Uuid::now_v7().to_string(), &asking_for("won")).await;

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

// Notes.

/// What answers a request to `/api/leads{rest}`, built by `change`.
async fn answered(pool: &PgPool, request: Request<Body>) -> Response {
    router(state(pool, "development"))
        .oneshot(request)
        .await
        .expect("the app responds")
}

/// A request that changes `/api/leads{rest}`, as the browser sends one: with
/// the origin the config names, and a JSON body when it has one.
fn change(
    method: &'static str,
    cookie: Option<&str>,
    rest: &str,
    body: Option<&str>,
) -> Request<Body> {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("/api/leads{rest}"))
        .header(header::ORIGIN, OWN_ORIGIN);
    if body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let body = body.map_or_else(Body::empty, |body| Body::from(body.to_owned()));
    request.body(body).expect("build request")
}

/// The body that says `body`.
fn saying(body: &str) -> String {
    json!({ "body": body }).to_string()
}

/// A note's path under its lead.
fn the_note(lead: Uuid, note: &str) -> String {
    format!("/{lead}/notes/{note}")
}

/// How many notes a lead has.
async fn notes_on(pool: &PgPool, lead: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM lead_notes WHERE lead_id = $1")
        .bind(lead)
        .fetch_one(pool)
        .await
        .expect("notes are counted")
}

/// The note's body, read from the database.
async fn body_of(pool: &PgPool, note: Uuid) -> String {
    sqlx::query_scalar("SELECT body FROM lead_notes WHERE id = $1")
        .bind(note)
        .fetch_one(pool)
        .await
        .expect("the body is read")
}

/// Whether the note's `updated_at` has moved past its `at`. The two start
/// equal, and only an edit moves the first.
async fn the_note_was_edited(pool: &PgPool, note: Uuid) -> bool {
    sqlx::query_scalar("SELECT updated_at > created_at FROM lead_notes WHERE id = $1")
        .bind(note)
        .fetch_one(pool)
        .await
        .expect("the answer is read")
}

#[sqlx::test]
async fn a_note_is_added_with_201_edited_with_200_and_deleted_with_204(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let lead = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;

    let response = answered(
        &pool,
        change(
            "POST",
            Some(&cookie),
            &format!("/{lead}/notes"),
            Some(&saying("  Called back, no answer.  ")),
        ),
    )
    .await;

    assert_eq!(response.status(), StatusCode::CREATED);
    let added = read_json(response).await;
    assert_eq!(
        added,
        json!({
            "id": added["id"],
            "at": added["at"],
            "author": "seller",
            "body": "Called back, no answer.",
            "updated_at": added["updated_at"],
        }),
        "the note comes back trimmed"
    );
    let note: Uuid = added["id"]
        .as_str()
        .expect("an id")
        .parse()
        .expect("a uuid");
    let path = the_note(lead, &note.to_string());
    let card = read_json(the_card(&pool, &cookie, &lead.to_string()).await).await;
    assert_eq!(
        card["timeline"],
        json!([
            { "kind": "arrived", "at": card["created_at"], "source": "web_form", "campaign": null },
            { "kind": "note", "id": added["id"], "at": added["at"], "author": "seller",
              "body": "Called back, no answer.", "updated_at": added["updated_at"] }
        ]),
        "the card shows the note"
    );

    let response = answered(
        &pool,
        change(
            "PATCH",
            Some(&cookie),
            &path,
            Some(&saying(" Called again: still interested. ")),
        ),
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let edited = read_json(response).await;
    assert_eq!(
        edited,
        json!({
            "id": added["id"],
            "at": added["at"],
            "author": "seller",
            "body": "Called again: still interested.",
            "updated_at": edited["updated_at"],
        }),
        "the edit keeps the note's id and its time, and comes back trimmed"
    );
    assert!(the_note_was_edited(&pool, note).await);
    let card = read_json(the_card(&pool, &cookie, &lead.to_string()).await).await;
    assert_eq!(
        card["timeline"][1]["body"],
        "Called again: still interested."
    );
    assert_eq!(card["timeline"][1]["updated_at"], edited["updated_at"]);

    let response = answered(&pool, change("DELETE", Some(&cookie), &path, None)).await;

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(notes_on(&pool, lead).await, 0);
    let card = read_json(the_card(&pool, &cookie, &lead.to_string()).await).await;
    assert_eq!(
        card["timeline"].as_array().expect("a timeline").len(),
        1,
        "the arrival alone is left: {}",
        card["timeline"]
    );

    // Gone is gone: the same request again does not find the note.
    let response = answered(&pool, change("DELETE", Some(&cookie), &path, None)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test]
async fn a_body_that_is_not_one_to_two_thousand_characters_answers_422(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let lead = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;
    let two_thousand = "a".repeat(2000);

    let response = answered(
        &pool,
        change(
            "POST",
            Some(&cookie),
            &format!("/{lead}/notes"),
            Some(&saying(&two_thousand)),
        ),
    )
    .await;

    assert_eq!(
        response.status(),
        StatusCode::CREATED,
        "two thousand characters are a note"
    );
    let note = read_json(response).await["id"]
        .as_str()
        .expect("an id")
        .to_owned();

    for body in [
        saying(""),
        saying("   "),
        saying("\n\t "),
        saying(&"a".repeat(2001)),
        r#"{}"#.to_owned(),
        r#"{"body":3}"#.to_owned(),
        r#"not json"#.to_owned(),
    ] {
        // Each goes where a body is read: adding one, and editing the one there is.
        let response = answered(
            &pool,
            change(
                "POST",
                Some(&cookie),
                &format!("/{lead}/notes"),
                Some(&body),
            ),
        )
        .await;
        expect_422(response, BAD_BODY, &format!("POST with {body}")).await;
        let response = answered(
            &pool,
            change("PATCH", Some(&cookie), &the_note(lead, &note), Some(&body)),
        )
        .await;
        expect_422(response, BAD_BODY, &format!("PATCH with {body}")).await;
    }
    assert_eq!(notes_on(&pool, lead).await, 1, "nothing more was written");
    let note: Uuid = note.parse().expect("a uuid");
    assert_eq!(
        body_of(&pool, note).await,
        two_thousand,
        "the note is as it was"
    );
    assert!(!the_note_was_edited(&pool, note).await);
}

#[sqlx::test]
async fn a_system_note_answers_403_to_an_edit_and_a_delete(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let lead = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;
    // What the app writes when the person writes again on an open card.
    let note = a_note(&pool, lead, Author::System, "Is it still available?").await;
    let path = the_note(lead, &note.to_string());

    let response = answered(
        &pool,
        change("PATCH", Some(&cookie), &path, Some(&saying("Rewritten."))),
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = read_json(response).await;
    assert_eq!(body["error"]["code"], "forbidden");
    let response = answered(&pool, change("DELETE", Some(&cookie), &path, None)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    assert_eq!(body_of(&pool, note).await, "Is it still available?");
    assert!(!the_note_was_edited(&pool, note).await);
    assert_eq!(notes_on(&pool, lead).await, 1);
}

#[sqlx::test]
async fn another_seller_s_lead_and_another_seller_s_note_answer_404(pool: PgPool) {
    let (cookie, ada) = signed_in(&pool, "ada@example.com").await;
    let (_, bob) = signed_in(&pool, "bob@example.com").await;
    let mine = a_lead(&pool, ada.id, "Grace Hopper", "+6591234567").await;
    let theirs = a_lead(&pool, bob.id, "Edsger Dijkstra", "+31201234567").await;
    let their_note = a_note(&pool, theirs, Author::Seller, "Bob's note").await;
    let nobodys = Uuid::now_v7();

    for (lead, note) in [
        (theirs, their_note),
        (theirs, nobodys),
        (mine, their_note),
        (mine, nobodys),
    ] {
        let path = the_note(lead, &note.to_string());
        for (method, body) in [("PATCH", Some(saying("Mine now."))), ("DELETE", None)] {
            let response =
                answered(&pool, change(method, Some(&cookie), &path, body.as_deref())).await;

            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method} {path}");
            let body = read_json(response).await;
            assert_eq!(body["error"]["code"], "not_found", "{method} {path}");
        }
    }
    for lead in [theirs, nobodys] {
        let response = answered(
            &pool,
            change(
                "POST",
                Some(&cookie),
                &format!("/{lead}/notes"),
                Some(&saying("Not mine.")),
            ),
        )
        .await;

        assert_eq!(response.status(), StatusCode::NOT_FOUND, "POST on {lead}");
        let body = read_json(response).await;
        assert_eq!(body["error"]["code"], "not_found", "POST on {lead}");
    }
    for path in [
        "/not-a-lead/notes/00000000-0000-0000-0000-000000000000".to_owned(),
        format!("/{mine}/notes/not-a-note"),
    ] {
        let response = answered(&pool, change("DELETE", Some(&cookie), &path, None)).await;

        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }

    assert_eq!(body_of(&pool, their_note).await, "Bob's note");
    assert_eq!(
        notes_on(&pool, theirs).await,
        1,
        "nothing was added to another seller's lead"
    );
    assert_eq!(notes_on(&pool, mine).await, 0);
}

#[sqlx::test]
async fn the_note_routes_answer_401_without_a_session(pool: PgPool) {
    let lead = Uuid::now_v7();
    let note = Uuid::now_v7();

    for request in [
        change(
            "POST",
            None,
            &format!("/{lead}/notes"),
            Some(&saying("No one.")),
        ),
        change(
            "PATCH",
            None,
            &the_note(lead, &note.to_string()),
            Some(&saying("No one.")),
        ),
        change("DELETE", None, &the_note(lead, &note.to_string()), None),
    ] {
        let response = answered(&pool, request).await;

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM lead_notes")
            .fetch_one(&pool)
            .await
            .expect("notes are counted"),
        0
    );
}
