//! `web_forms`'s own tests: the form's row, on a database.

use ts_rs::{Config, TS};

use crate::health::types_export_dir;
use crate::identity::{Seller, seller};
use crate::web_forms::form::{FormSettings, FormSwitch, a_slug, get_or_create, set_enabled};
use crate::web_forms::submit::{FormPage, Submission};
use sqlx::PgPool;
use uuid::Uuid;

/// A seller at `email`, whose form a test asks for.
async fn a_seller(pool: &PgPool, email: &str) -> Seller {
    let mut conn = pool.acquire().await.expect("a connection");
    seller::create(&mut conn, email, "Ada Lovelace", None)
        .await
        .expect("a seller is created")
}

/// How many rows a statement finds. Its one parameter is a seller's id.
async fn rows(pool: &PgPool, sql: &'static str, seller: Uuid) -> i64 {
    sqlx::query_scalar(sql)
        .bind(seller)
        .fetch_one(pool)
        .await
        .expect("rows are counted")
}

/// How many forms exist.
async fn forms(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM lead_forms")
        .fetch_one(pool)
        .await
        .expect("forms are counted")
}

// The row.

#[sqlx::test]
async fn no_form_exists_until_the_seller_asks_and_then_there_is_one(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    assert_eq!(forms(&pool).await, 0, "a seller starts with no form");

    let form = get_or_create(&pool, ada.id)
        .await
        .expect("the form is made");

    assert!(form.enabled, "a new form is on");
    assert_eq!(forms(&pool).await, 1);

    let again = get_or_create(&pool, ada.id)
        .await
        .expect("the form is read");

    assert_eq!(again, form, "the next ask answers the form that exists");
    assert_eq!(forms(&pool).await, 1);
}

#[test]
fn a_slug_is_sixteen_characters_a_link_carries_safely() {
    let slug = a_slug().expect("random bytes are available");

    assert_eq!(slug.len(), 16, "{slug}");
    assert!(
        slug.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
        "{slug}"
    );
}

#[sqlx::test]
async fn two_first_asks_at_once_leave_one_form(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;

    let (first, second) = tokio::join!(get_or_create(&pool, ada.id), get_or_create(&pool, ada.id));
    let first = first.expect("the first ask is answered");
    let second = second.expect("the second ask is answered");

    assert_eq!(first, second, "both asks answer the one form");
    assert_eq!(forms(&pool).await, 1);
}

#[sqlx::test]
async fn two_sellers_get_two_slugs(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let bob = a_seller(&pool, "bob@example.com").await;

    let adas = get_or_create(&pool, ada.id)
        .await
        .expect("Ada's form is made");
    let bobs = get_or_create(&pool, bob.id)
        .await
        .expect("Bob's form is made");

    assert_ne!(adas.slug, bobs.slug);
    assert_eq!(forms(&pool).await, 2);
}

#[sqlx::test]
async fn a_form_is_switched_off_and_on_again(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let bob = a_seller(&pool, "bob@example.com").await;
    let form = get_or_create(&pool, ada.id)
        .await
        .expect("the form is made");

    let off = set_enabled(&pool, ada.id, false)
        .await
        .expect("the switch is written")
        .expect("Ada has a form");

    assert!(!off.enabled);
    assert_eq!(off.slug, form.slug, "the link stays the link");
    assert!(off.updated_at > form.updated_at, "the change is recorded");
    assert!(
        !get_or_create(&pool, ada.id)
            .await
            .expect("the form is read")
            .enabled,
        "the next ask finds the form off"
    );

    let on = set_enabled(&pool, ada.id, true)
        .await
        .expect("the switch is written")
        .expect("Ada has a form");

    assert!(on.enabled);

    // A seller with no form has none to switch.
    assert_eq!(
        set_enabled(&pool, bob.id, false)
            .await
            .expect("the question is answered"),
        None
    );
    assert_eq!(forms(&pool).await, 1, "no form was made by a switch");
}

#[sqlx::test]
async fn deleting_a_seller_removes_its_form(pool: PgPool) {
    let ada = a_seller(&pool, "ada@example.com").await;
    let bob = a_seller(&pool, "bob@example.com").await;
    get_or_create(&pool, ada.id)
        .await
        .expect("Ada's form is made");
    get_or_create(&pool, bob.id)
        .await
        .expect("Bob's form is made");

    seller::delete(&pool, ada.id)
        .await
        .expect("the seller is deleted");

    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM lead_forms WHERE seller_id = $1",
            ada.id
        )
        .await,
        0
    );
    assert_eq!(
        rows(
            &pool,
            "SELECT count(*) FROM lead_forms WHERE seller_id = $1",
            bob.id
        )
        .await,
        1,
        "another seller's form stays"
    );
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
        ("FormPage", FormPage::export),
        ("FormSettings", FormSettings::export),
        ("FormSwitch", FormSwitch::export),
        ("Submission", Submission::export),
    ]
}

#[test]
fn typescript_bindings_match_the_rust_types() -> Result<(), Box<dyn std::error::Error>> {
    let tmp =
        TempDir(std::env::temp_dir().join(format!("leadbuzz-ts-web-forms-{}", Uuid::now_v7())));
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
            "{} is out of date with {name} under server/src/web_forms; run `just types`",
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
