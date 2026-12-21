//! `leads`'s own tests: the phone number, and the intake on a database.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use ts_rs::{Config, TS};

use crate::health::types_export_dir;
use crate::identity::{Seller, seller};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::intake::{ARRIVED, InboundLead, Ingested, InvalidLead, LeadsError, Source, ingest};
use super::lead::{
    Lead, LeadCard, LeadCounts, LeadItem, LeadPage, NoteBody, Search, Status, StatusChange,
    decode_cursor, encode_cursor, get_lead,
};
use super::phone::{is_e164, normalize_phone};
use super::timeline::{Author, Note, Setting, StatusError, TimelineItem, set_status};

// The intake, on a database. Each test has its own database.

/// A seller at `email`, whose leads a test makes.
async fn a_seller(pool: &PgPool, email: &str) -> Seller {
    let mut conn = pool.acquire().await.expect("a connection");
    seller::create(&mut conn, email, "Ada Lovelace", None)
        .await
        .expect("a seller is created")
}

/// A lead as a source submits one: valid, and new.
fn a_lead(seller_id: Uuid) -> InboundLead {
    InboundLead {
        seller_id,
        name: "Grace Hopper".to_owned(),
        phone: "+6591234567".to_owned(),
        message: "Is it still available?".to_owned(),
        source: Source::WebForm,
        campaign: Some("launch-offer".to_owned()),
        external_id: Some("submission-1".to_owned()),
    }
}

/// How many rows a statement with no parameters finds.
async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(pool)
        .await
        .expect("rows are counted")
}

/// How many rows a statement finds. Its one parameter is a seller's id.
async fn rows(pool: &PgPool, sql: &'static str, seller: Uuid) -> i64 {
    sqlx::query_scalar(sql)
        .bind(seller)
        .fetch_one(pool)
        .await
        .expect("rows are counted")
}

/// `ingest` of `lead` on its own transaction, which then commits: what
/// `ingest` answered, and whether the commit went through.
async fn settled(pool: &PgPool, lead: InboundLead) -> (Result<Ingested, LeadsError>, bool) {
    let mut tx = pool.begin().await.expect("a transaction");
    let ingested = ingest(&mut tx, lead).await;
    let committed = tx.commit().await.is_ok();
    (ingested, committed)
}

/// A lead that `ingest` makes a new card of, on a transaction that commits:
/// the card's id.
async fn a_card(pool: &PgPool, lead: InboundLead) -> Uuid {
    let (ingested, committed) = settled(pool, lead).await;
    assert!(committed, "the transaction commits");
    match ingested.expect("the lead is ingested") {
        Ingested::Created { lead_id } => lead_id,
        other => panic!("a new lead is created, not {other:?}"),
    }
}

#[test]
fn a_source_has_the_name_the_database_and_the_api_use() {
    assert_eq!(Source::WebForm.as_str(), "web_form");
    assert_eq!(Source::MetaLeadAd.as_str(), "meta_lead_ad");
}

#[sqlx::test]
async fn a_new_lead_writes_one_row_and_one_arrived_job(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let mut tx = pool.begin().await.expect("a transaction");

    let ingested = ingest(&mut tx, a_lead(ada.id))
        .await
        .expect("the lead is ingested");
    tx.commit().await.expect("the transaction commits");

    let Ingested::Created { lead_id } = ingested else {
        panic!("a new lead is created, not {ingested:?}");
    };
    let lead = sqlx::query_as::<
        _,
        (
            Uuid,
            Uuid,
            String,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            String,
        ),
    >(
        "SELECT id, seller_id, name, phone, message, source, campaign, external_id, status
         FROM leads",
    )
    .fetch_one(&pool)
    .await
    .expect("the one lead is read");
    assert_eq!(
        lead,
        (
            lead_id,
            ada.id,
            "Grace Hopper".to_owned(),
            "+6591234567".to_owned(),
            "Is it still available?".to_owned(),
            "web_form".to_owned(),
            Some("launch-offer".to_owned()),
            Some("submission-1".to_owned()),
            "new".to_owned(),
        )
    );

    let job = sqlx::query_as::<_, (String, Value)>("SELECT kind, payload FROM jobs")
        .fetch_one(&pool)
        .await
        .expect("the one job is read");
    assert_eq!(job.0, ARRIVED);
    assert_eq!(
        job.1,
        json!({ "lead_id": lead_id, "seller_id": ada.id }),
        "the job carries the lead and its seller"
    );
}

#[sqlx::test]
async fn a_rollback_leaves_neither_the_lead_nor_the_job(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let mut tx = pool.begin().await.expect("a transaction");

    ingest(&mut tx, a_lead(ada.id))
        .await
        .expect("the lead is ingested");
    tx.rollback().await.expect("the transaction rolls back");

    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM leads WHERE seller_id = $1",
            ada.id
        )
        .await,
        0
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM jobs").await, 0);
}

#[sqlx::test]
async fn a_lead_that_is_not_valid_is_refused_before_any_write(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;

    // The bounds, and one past each.
    let hundred = "x".repeat(100);
    let cases: Vec<(&str, InvalidLead, InboundLead)> = [
        ("a phone that is not E.164", InvalidLead::Phone, {
            let mut lead = a_lead(ada.id);
            lead.phone = "+65 9123 4567".to_owned();
            lead
        }),
        ("a phone with no country code", InvalidLead::Phone, {
            let mut lead = a_lead(ada.id);
            lead.phone = "6591234567".to_owned();
            lead
        }),
        ("an empty name", InvalidLead::Name, {
            let mut lead = a_lead(ada.id);
            lead.name = String::new();
            lead
        }),
        ("a blank name", InvalidLead::Name, {
            let mut lead = a_lead(ada.id);
            lead.name = "   ".to_owned();
            lead
        }),
        ("a name of 101 characters", InvalidLead::Name, {
            let mut lead = a_lead(ada.id);
            lead.name = format!("{hundred}x");
            lead
        }),
        ("a message of 2001 characters", InvalidLead::Message, {
            let mut lead = a_lead(ada.id);
            lead.message = "x".repeat(2001);
            lead
        }),
        ("a campaign tag of 101 characters", InvalidLead::Campaign, {
            let mut lead = a_lead(ada.id);
            lead.campaign = Some(format!("{hundred}x"));
            lead
        }),
        (
            "an external id of 201 characters",
            InvalidLead::ExternalId,
            {
                let mut lead = a_lead(ada.id);
                lead.external_id = Some("x".repeat(201));
                lead
            },
        ),
    ]
    .into();

    for (why, expected, lead) in cases {
        let mut tx = pool.begin().await.expect("a transaction");
        let refused = ingest(&mut tx, lead)
            .await
            .expect_err("the lead is refused");
        // Nothing failed inside the transaction, so it commits as it is.
        tx.commit().await.expect("the transaction is still usable");

        assert!(
            matches!(refused, LeadsError::Invalid(found) if found == expected),
            "{why}: {refused}"
        );
        assert_eq!(
            rows(
                &pool,
                "SELECT count(*) FROM leads WHERE seller_id = $1",
                ada.id
            )
            .await,
            0,
            "{why}: no lead is written"
        );
        assert_eq!(
            count(&pool, "SELECT count(*) FROM jobs").await,
            0,
            "{why}: no job is written"
        );
    }
}

#[sqlx::test]
async fn the_longest_name_and_message_are_accepted(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let mut lead = a_lead(ada.id);
    // Characters are counted, not bytes.
    lead.name = "é".repeat(100);
    lead.message = "x".repeat(2000);
    lead.campaign = Some("x".repeat(100));
    lead.external_id = Some("x".repeat(200));

    let mut tx = pool.begin().await.expect("a transaction");
    let ingested = ingest(&mut tx, lead).await.expect("the lead is valid");
    tx.commit().await.expect("the transaction commits");

    assert!(matches!(ingested, Ingested::Created { .. }));
    let stored: (i32, i32) =
        sqlx::query_as("SELECT length(name), length(message) FROM leads WHERE seller_id = $1")
            .bind(ada.id)
            .fetch_one(&pool)
            .await
            .expect("the lead is read");
    assert_eq!(stored, (100, 2000));
}

#[sqlx::test]
async fn the_table_refuses_a_status_or_a_source_it_does_not_know(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;

    for sql in [
        "INSERT INTO leads (id, seller_id, name, phone, source)
         VALUES ($1, $2, 'Ada', '+6591234567', 'carrier_pigeon')",
        "INSERT INTO leads (id, seller_id, name, phone, source, status)
         VALUES ($1, $2, 'Ada', '+6591234567', 'web_form', 'pending')",
    ] {
        let err = sqlx::query(sql)
            .bind(Uuid::now_v7())
            .bind(ada.id)
            .execute(&pool)
            .await
            .expect_err("the row is refused");
        assert!(
            err.as_database_error()
                .is_some_and(|e| e.is_check_violation()),
            "{sql}: {err}"
        );
    }
}

#[sqlx::test]
async fn a_lead_needs_its_seller(pool: PgPool) {
    let gone = Uuid::now_v7();
    let mut tx = pool.begin().await.expect("a transaction");

    let refused = ingest(&mut tx, a_lead(gone))
        .await
        .expect_err("no seller, no lead");

    assert!(matches!(refused, LeadsError::Database(_)));
    tx.rollback().await.expect("the transaction rolls back");
}

// The dedupe rules. Each rule has its own database.

#[sqlx::test]
async fn a_submission_delivered_twice_is_one_lead(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let first = a_card(&pool, a_lead(ada.id)).await;

    let (again, committed) = settled(&pool, a_lead(ada.id)).await;

    assert!(committed, "the transaction commits");
    assert_eq!(
        again.expect("the lead is ingested"),
        Ingested::DeliveredTwice { lead_id: first }
    );
    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM leads WHERE seller_id = $1",
            ada.id
        )
        .await,
        1
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM lead_notes").await, 0);
    assert_eq!(count(&pool, "SELECT count(*) FROM jobs").await, 1);

    // Another source with the same external id is another submission.
    let mut other = a_lead(ada.id);
    other.source = Source::MetaLeadAd;
    other.phone = "+6598765432".to_owned();
    assert_ne!(a_card(&pool, other).await, first);
}

#[sqlx::test]
async fn the_same_person_while_their_card_is_open_adds_one_note_and_no_card(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let first = a_card(&pool, a_lead(ada.id)).await;

    for (repeats, set_status) in [
        "UPDATE leads SET status = 'new' WHERE id = $1",
        "UPDATE leads SET status = 'contacted' WHERE id = $1",
        "UPDATE leads SET status = 'qualified' WHERE id = $1",
    ]
    .into_iter()
    .enumerate()
    {
        let status = set_status.trim_start_matches("UPDATE leads SET status = '");
        let status = status.trim_end_matches("' WHERE id = $1");
        sqlx::query(set_status)
            .bind(first)
            .execute(&pool)
            .await
            .expect("the status is set");

        let mut again = a_lead(ada.id);
        again.external_id = Some("submission-2".to_owned());
        again.message = "Is it still available? Please call.".to_owned();
        let (again, committed) = settled(&pool, again).await;

        assert!(committed, "{status}: the transaction commits");
        assert_eq!(
            again.expect("the lead is ingested"),
            Ingested::StillOpen { lead_id: first },
            "{status}: the card is open"
        );
        assert_eq!(
            count(&pool, "SELECT count(*) FROM lead_notes").await,
            repeats as i64 + 1
        );
    }

    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM leads WHERE seller_id = $1",
            ada.id
        )
        .await,
        1
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM jobs").await, 1);
    let notes = sqlx::query_as::<_, (String, String)>("SELECT author, body FROM lead_notes")
        .fetch_all(&pool)
        .await
        .expect("the notes are read");
    let system_note = (
        "system".to_owned(),
        "Is it still available? Please call.".to_owned(),
    );
    assert_eq!(notes, vec![system_note; 3]);
}

#[sqlx::test]
async fn the_same_person_once_their_card_is_closed_gets_a_new_card_and_a_new_event(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let first = a_card(&pool, a_lead(ada.id)).await;

    sqlx::query("UPDATE leads SET status = 'won' WHERE id = $1")
        .bind(first)
        .execute(&pool)
        .await
        .expect("the card is won");
    let mut again = a_lead(ada.id);
    again.external_id = Some("submission-2".to_owned());
    let second = a_card(&pool, again).await;
    assert_ne!(second, first, "a card once won is not an open card");

    sqlx::query("UPDATE leads SET status = 'lost' WHERE id = $1")
        .bind(second)
        .execute(&pool)
        .await
        .expect("the card is lost");
    let mut once_more = a_lead(ada.id);
    once_more.external_id = Some("submission-3".to_owned());
    let third = a_card(&pool, once_more).await;
    assert_ne!(third, second, "a card once lost is not an open card");

    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM leads WHERE seller_id = $1",
            ada.id
        )
        .await,
        3
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM jobs").await,
        3,
        "one event per card"
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM lead_notes").await, 0);
}

#[sqlx::test]
async fn no_rule_reaches_across_sellers(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let bob = a_seller(&pool, "bob@example.com").await;

    let adas = a_card(&pool, a_lead(ada.id)).await;
    let bobs = a_card(&pool, a_lead(bob.id)).await;

    assert_ne!(
        bobs, adas,
        "the same person and the same submission are another seller's own card"
    );
}

#[sqlx::test]
async fn two_ingests_of_one_phone_at_once_leave_one_card(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let mut one = a_lead(ada.id);
    one.external_id = Some("submission-1".to_owned());
    let mut other = a_lead(ada.id);
    other.external_id = Some("submission-2".to_owned());

    // Each on its own transaction, and both are waited for.
    let (first, second) = tokio::join!(settled(&pool, one), settled(&pool, other));

    assert!(
        first.1 && second.1,
        "both transactions commit: {first:?} {second:?}"
    );
    let outcomes = [
        first.0.expect("the first lead is ingested"),
        second.0.expect("the second lead is ingested"),
    ];
    let created = outcomes
        .iter()
        .find_map(|outcome| match outcome {
            Ingested::Created { lead_id } => Some(*lead_id),
            _ => None,
        })
        .expect("one of them is a new card");
    assert!(
        outcomes.contains(&Ingested::StillOpen { lead_id: created }),
        "the other finds that card open: {outcomes:?}"
    );
    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM leads WHERE seller_id = $1",
            ada.id
        )
        .await,
        1
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM jobs").await,
        1,
        "one event"
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM lead_notes").await,
        1,
        "at most one note"
    );
}

#[sqlx::test]
async fn deleting_a_seller_removes_its_leads_its_events_and_its_notes(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let lead_id = a_card(&pool, a_lead(ada.id)).await;
    // A repeat while the card is open leaves a note.
    let mut again = a_lead(ada.id);
    again.external_id = Some("submission-2".to_owned());
    assert_eq!(
        settled(&pool, again).await.0.expect("the lead is ingested"),
        Ingested::StillOpen { lead_id }
    );
    sqlx::query(
        "INSERT INTO lead_status_events (id, lead_id, from_status, to_status)
         VALUES ($1, $2, 'new', 'contacted')",
    )
    .bind(Uuid::now_v7())
    .bind(lead_id)
    .execute(&pool)
    .await
    .expect("a status event is written");

    seller::delete(&pool, ada.id)
        .await
        .expect("the seller is deleted");

    assert_eq!(count(&pool, "SELECT count(*) FROM leads").await, 0);
    assert_eq!(
        count(&pool, "SELECT count(*) FROM lead_status_events").await,
        0
    );
    assert_eq!(count(&pool, "SELECT count(*) FROM lead_notes").await, 0);
}

// The card.

#[sqlx::test]
async fn a_lead_is_read_through_its_own_seller(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let bob = a_seller(&pool, "bob@example.com").await;
    let lead_id = a_card(&pool, a_lead(ada.id)).await;
    a_card(&pool, a_lead(bob.id)).await;
    let mut conn = pool.acquire().await.expect("a connection");

    let read = get_lead(&mut conn, ada.id, lead_id)
        .await
        .expect("the lead is read");

    assert_eq!(read.map(|lead| lead.id), Some(lead_id));
    assert_eq!(
        get_lead(&mut conn, bob.id, lead_id)
            .await
            .expect("the question is answered"),
        None,
        "another seller's lead does not exist"
    );
}

// The status change.

/// `set_status` of `to` for a lead of `seller`'s, on a transaction that
/// commits.
async fn the_status_becomes(pool: &PgPool, seller: Uuid, lead: Uuid, to: Status) {
    let mut tx = pool.begin().await.expect("a transaction");
    set_status(&mut tx, seller, lead, to)
        .await
        .expect("the status is set");
    tx.commit().await.expect("the transaction commits");
}

/// Waits until a transaction is waiting on another's lock: the update a
/// held transaction blocks. Gives up after ten seconds.
async fn until_one_waits(pool: &PgPool) {
    for _ in 0..1_000 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_locks WHERE locktype = 'transactionid' AND NOT granted",
        )
        .fetch_one(pool)
        .await
        .expect("locks are counted");
        if waiting > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no transaction came to wait on a lock");
}

#[sqlx::test]
async fn two_closed_cards_of_one_person_reopened_at_once_leave_one_open(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let first = a_card(&pool, a_lead(ada.id)).await;
    the_status_becomes(&pool, ada.id, first, Status::Lost).await;
    // The same person wrote again once their card was closed: a new
    // submission, and so a new card.
    let mut again = a_lead(ada.id);
    again.external_id = Some("submission-2".to_owned());
    let second = a_card(&pool, again).await;
    the_status_becomes(&pool, ada.id, second, Status::Lost).await;

    // One reopening is written and held uncommitted, and the other's update
    // has to wait on it.
    let mut held = pool.begin().await.expect("a transaction");
    assert!(matches!(
        set_status(&mut held, ada.id, second, Status::New).await,
        Ok(Some(Setting::Changed))
    ));
    let mut waiting = pool.begin().await.expect("a transaction");
    let behind =
        tokio::spawn(async move { set_status(&mut waiting, ada.id, first, Status::New).await });
    until_one_waits(&pool).await;
    held.commit().await.expect("the held change commits");

    let behind = behind.await.expect("the waiting change finishes");
    assert!(
        matches!(behind, Err(StatusError::CardOpen)),
        "the one that waited is refused, not broken: {behind:?}"
    );
    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM leads
             WHERE seller_id = $1 AND status IN ('new', 'contacted', 'qualified')",
            ada.id
        )
        .await,
        1,
        "one open card"
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM lead_status_events").await,
        3,
        "two closings and one reopening"
    );
}

// The list's cursor and search.

#[test]
fn a_cursor_carries_the_last_row_s_position_and_gives_it_back() {
    let at = "2026-12-21T04:41:07.553791Z"
        .parse::<DateTime<Utc>>()
        .expect("a time");
    let id = Uuid::now_v7();

    let cursor = encode_cursor(at, id);

    assert_eq!(decode_cursor(&cursor), Some((at, id)));
}

#[test]
fn a_cursor_has_no_character_a_query_string_gives_a_meaning_to() {
    for at in [
        "1970-01-01T00:00:00Z",
        "2026-12-21T04:41:07.553791Z",
        "9999-12-31T23:59:59.999999Z",
    ] {
        let at = at.parse::<DateTime<Utc>>().expect("a time");
        let cursor = encode_cursor(at, Uuid::now_v7());

        assert!(
            cursor
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
            "{cursor}"
        );
    }
}

#[test]
fn a_position_the_app_did_not_issue_decodes_to_nothing() {
    assert_eq!(decode_cursor(""), None);
    assert_eq!(decode_cursor("abc"), None);
    assert_eq!(
        decode_cursor(&URL_SAFE_NO_PAD.encode("not a position")),
        None
    );
    assert_eq!(
        decode_cursor(&URL_SAFE_NO_PAD.encode("2026-12-21T04:41:07.553791Z|not-a-uuid")),
        None
    );
}

#[test]
fn a_search_is_a_pattern_for_the_name_and_its_digits_for_the_phone() {
    let search = Search::new("+65 9123");

    assert_eq!(search.pattern, "%+65 9123%");
    assert_eq!(search.digits.as_deref(), Some("%659123%"));
}

#[test]
fn a_search_with_no_digit_has_no_phone_pattern() {
    // An empty pattern would match every phone.
    assert_eq!(Search::new("gra").digits, None);
}

#[test]
fn a_percent_or_an_underscore_in_a_search_matches_only_itself() {
    assert_eq!(Search::new("100%").pattern, r"%100\%%");
    assert_eq!(Search::new("under_score").pattern, r"%under\_score%");
    assert_eq!(Search::new(r"a\b").pattern, r"%a\\b%");
}

#[test]
fn a_status_and_a_source_are_named_the_same_way_by_the_database_and_the_api() {
    for status in [
        Status::New,
        Status::Contacted,
        Status::Qualified,
        Status::Won,
        Status::Lost,
    ] {
        assert_eq!(json!(status), status.as_str());
        assert_eq!(Status::from_name(status.as_str()), Some(status));
    }
    for source in [Source::WebForm, Source::MetaLeadAd] {
        assert_eq!(json!(source), source.as_str());
        assert_eq!(Source::from_name(source.as_str()), Some(source));
    }
    for author in [Author::Seller, Author::System] {
        assert_eq!(json!(author), author.as_str());
        assert_eq!(Author::from_name(author.as_str()), Some(author));
    }
    assert_eq!(Status::from_name("pending"), None);
    assert_eq!(Source::from_name("carrier_pigeon"), None);
    assert_eq!(Author::from_name("ada"), None);
}

// The phone number.

#[test]
fn spaces_dashes_and_dots_come_off_and_the_digits_stay() {
    assert_eq!(normalize_phone("+65 9123 4567"), "+6591234567");
    assert_eq!(normalize_phone("+65-9123.4567"), "+6591234567");
    assert!(is_e164("+6591234567"));
}

#[test]
fn brackets_come_off_but_no_country_code_goes_on() {
    assert_eq!(normalize_phone("(65) 9123 4567"), "6591234567");
    assert!(!is_e164("6591234567"));
}

#[test]
fn a_leading_zero_is_refused() {
    assert!(!is_e164("+0659123456"));
}

#[test]
fn fifteen_digits_are_the_most() {
    assert!(is_e164("+123456789012345"));
    assert!(!is_e164("+1234567890123456"));
}

#[test]
fn one_digit_is_enough_and_none_is_not() {
    assert!(is_e164("+1"));
    assert!(!is_e164("+"));
    assert!(!is_e164(""));
}

#[test]
fn a_letter_is_left_alone_and_refused() {
    assert_eq!(normalize_phone("+65 9123 ABC"), "+659123ABC");
    assert!(!is_e164("+659123ABC"));
}

#[test]
fn a_leading_00_stays() {
    assert_eq!(normalize_phone("0065 9123 4567"), "006591234567");
    assert!(!is_e164("006591234567"));
}

#[test]
fn a_slash_stays() {
    assert_eq!(normalize_phone("+65 9123/4567"), "+659123/4567");
    assert!(!is_e164("+659123/4567"));
}

#[test]
fn only_the_digits_zero_to_nine_count_as_digits() {
    // Arabic-Indic digits are digits to Unicode, and not to E.164.
    assert!(!is_e164("+١٢٣"));
}

#[test]
fn a_number_already_e164_is_left_as_it_is() {
    assert_eq!(normalize_phone("+6591234567"), "+6591234567");
}

// ---- The TypeScript bindings ----

struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A type the module exports for the client: its file, and how it is written.
type Exported = (&'static str, fn(&Config) -> Result<(), ts_rs::ExportError>);

fn exported_types() -> Vec<Exported> {
    vec![
        ("Status", Status::export),
        ("Source", Source::export),
        ("LeadItem", LeadItem::export),
        ("LeadCounts", LeadCounts::export),
        ("LeadPage", LeadPage::export),
        ("Author", Author::export),
        ("TimelineItem", TimelineItem::export),
        ("Lead", Lead::export),
        ("LeadCard", LeadCard::export),
        ("StatusChange", StatusChange::export),
        ("Note", Note::export),
        ("NoteBody", NoteBody::export),
    ]
}

#[test]
fn typescript_bindings_match_the_rust_types() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir(std::env::temp_dir().join(format!("leadbuzz-ts-leads-{}", Uuid::now_v7())));
    std::fs::create_dir_all(&tmp.0)?;
    let config = Config::new().with_out_dir(&tmp.0);

    for (name, export) in exported_types() {
        export(&config)?;

        let committed_path = types_export_dir().join(format!("{name}.ts"));
        let committed = std::fs::read_to_string(&committed_path).unwrap_or_else(|err| {
            panic!(
                "missing generated binding {}; run `just types` ({err})",
                committed_path.display()
            )
        });
        let generated = std::fs::read_to_string(tmp.0.join(format!("{name}.ts")))?;

        assert_eq!(
            committed,
            generated,
            "{} is out of date with {name} under server/src/leads; run `just types`",
            committed_path.display()
        );
    }
    Ok(())
}

#[test]
#[ignore = "run via `just types`"]
fn export_typescript_bindings() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = types_export_dir();
    std::fs::create_dir_all(&out_dir)?;
    let config = Config::new().with_out_dir(&out_dir);

    for (_, export) in exported_types() {
        export(&config)?;
    }
    Ok(())
}
