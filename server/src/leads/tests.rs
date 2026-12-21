//! `leads`'s own tests: the phone number, and the intake on a database.

use crate::identity::{Seller, seller};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::intake::{ARRIVED, InboundLead, Ingested, InvalidLead, LeadsError, Source, ingest};
use super::phone::{is_e164, normalize_phone};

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

/// How many rows a statement finds. Its one parameter is a seller's id.
async fn rows(pool: &PgPool, sql: &'static str, seller: Uuid) -> i64 {
    sqlx::query_scalar(sql)
        .bind(seller)
        .fetch_one(pool)
        .await
        .expect("rows are counted")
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
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
        .fetch_one(&pool)
        .await
        .expect("the jobs are counted");
    assert_eq!(jobs, 0);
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
        let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
            .fetch_one(&pool)
            .await
            .expect("the jobs are counted");
        assert_eq!(jobs, 0, "{why}: no job is written");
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
