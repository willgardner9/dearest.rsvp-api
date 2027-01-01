mod common;

use axum::http::{Method, StatusCode};
use chrono::{DateTime, FixedOffset};
use common::{TestApp, TestResponse};
use dearest::entities::sites::{self, SecurityLevel};
use sea_orm::ConnectionTrait;
use sea_orm::{EntityTrait, PaginatorTrait};
use serde_json::{Value, json};
use uuid::Uuid;

async fn get_site(app: &TestApp, cookie: &str, tenant: Uuid) -> TestResponse {
    app.request(
        Method::GET,
        &format!("/tenants/{tenant}/site"),
        None,
        Some(cookie),
    )
    .await
}

async fn save_slug(app: &TestApp, cookie: &str, tenant: Uuid, slug: &str) -> TestResponse {
    app.request(
        Method::PUT,
        &format!("/tenants/{tenant}/site/settings"),
        Some(json!({ "slug": slug })),
        Some(cookie),
    )
    .await
}

async fn save_settings(app: &TestApp, cookie: &str, tenant: Uuid, body: Value) -> TestResponse {
    app.request(
        Method::PUT,
        &format!("/tenants/{tenant}/site/settings"),
        Some(body),
        Some(cookie),
    )
    .await
}

/// A well-formed version for requests that fail before the version check.
const NO_VERSION: &str = "2027-01-01T00:00:00Z";

async fn save_draft(
    app: &TestApp,
    cookie: &str,
    tenant: Uuid,
    draft: &Value,
    updated_at: &Value,
) -> TestResponse {
    app.request(
        Method::PUT,
        &format!("/tenants/{tenant}/site/draft"),
        Some(json!({ "draft": draft, "updated_at": updated_at })),
        Some(cookie),
    )
    .await
}

async fn publish(app: &TestApp, cookie: &str, tenant: Uuid, updated_at: &Value) -> TestResponse {
    app.request(
        Method::POST,
        &format!("/tenants/{tenant}/site/publish"),
        Some(json!({ "updated_at": updated_at })),
        Some(cookie),
    )
    .await
}

/// A wedding with a site, and the site as the API returns it.
async fn saved_site(app: &TestApp) -> (String, Uuid, Value) {
    let (cookie, tenant) = wedding(app, "alex@example.com").await;
    let response = save_slug(app, &cookie, tenant, "alex-and-sam").await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    (cookie, tenant, response.body)
}

fn document(title: &str) -> Value {
    json!({ "schemaVersion": 1, "title": title })
}

fn date(value: &Value) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(value.as_str().expect("a date")).expect("date is RFC 3339")
}

async fn row(app: &TestApp, tenant: Uuid) -> Option<sites::Model> {
    sites::Entity::find_by_id(tenant)
        .one(&app.db)
        .await
        .unwrap()
}

async fn row_count(app: &TestApp) -> u64 {
    sites::Entity::find().count(&app.db).await.unwrap()
}

/// A verified user and a wedding of that user.
async fn wedding(app: &TestApp, email: &str) -> (String, Uuid) {
    let cookie = app.verified_user(email).await;
    let tenant = app.create_tenant(&cookie, "Alex & Sam").await;
    (cookie, tenant)
}

#[tokio::test]
async fn site_is_null_before_the_first_save() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let response = get_site(&app, &cookie, tenant).await;
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.body, json!({ "site": null }));
}

#[tokio::test]
async fn first_save_publishes_the_default_document() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let response = save_slug(&app, &cookie, tenant, "alex-and-sam").await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body["slug"], "alex-and-sam");
    assert_eq!(response.body["security_level"], "open");
    let published_at = response.body["published_at"].as_str().expect("a date");
    DateTime::parse_from_rfc3339(published_at).expect("date is RFC 3339");

    let site = row(&app, tenant).await.expect("a row");
    assert_eq!(site.published.as_ref(), Some(&site.draft));
    assert_eq!(site.draft["schemaVersion"], 1);
    assert_eq!(site.draft["pages"].as_array().unwrap().len(), 2);
    assert_eq!(site.security_level, SecurityLevel::Open);
    assert_eq!(site.password, None);
}

#[tokio::test]
async fn taken_slug_gives_409() {
    let app = TestApp::spawn().await;
    let (first, first_tenant) = wedding(&app, "alex@example.com").await;
    let (second, second_tenant) = wedding(&app, "eve@example.com").await;
    let saved = save_slug(&app, &first, first_tenant, "alex-and-sam").await;
    assert_eq!(saved.status, StatusCode::OK);

    let response = save_slug(&app, &second, second_tenant, "Alex-And-Sam").await;
    assert_eq!(response.status, StatusCode::CONFLICT);
    assert_eq!(response.body, json!({ "error": "slug_taken" }));
    assert_eq!(row(&app, second_tenant).await, None);
}

#[tokio::test]
async fn slug_change_to_a_taken_slug_gives_409() {
    let app = TestApp::spawn().await;
    let (first, first_tenant) = wedding(&app, "alex@example.com").await;
    let (second, second_tenant) = wedding(&app, "eve@example.com").await;
    save_slug(&app, &first, first_tenant, "alex-and-sam").await;
    save_slug(&app, &second, second_tenant, "eve-and-kim").await;

    let response = save_slug(&app, &second, second_tenant, "alex-and-sam").await;
    assert_eq!(response.status, StatusCode::CONFLICT);
    assert_eq!(response.body, json!({ "error": "slug_taken" }));
    let site = row(&app, second_tenant).await.expect("a row");
    assert_eq!(site.slug, "eve-and-kim");
}

#[tokio::test]
async fn same_slug_again_is_ok() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let first = save_slug(&app, &cookie, tenant, "alex-and-sam").await;
    assert_eq!(first.status, StatusCode::OK);
    let second = save_slug(&app, &cookie, tenant, "alex-and-sam").await;
    assert_eq!(second.status, StatusCode::OK, "{:?}", second.body);
    assert_eq!(row_count(&app).await, 1);
}

#[tokio::test]
async fn slug_change_keeps_the_document_and_the_dates() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    save_slug(&app, &cookie, tenant, "alex-and-sam").await;
    let before = row(&app, tenant).await.expect("a row");

    let response = save_slug(&app, &cookie, tenant, "sam-and-alex").await;
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.body["slug"], "sam-and-alex");
    let after = row(&app, tenant).await.expect("a row");
    assert_eq!(after.slug, "sam-and-alex");
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(after.published_at, before.published_at);
    assert_eq!(after.draft, before.draft);
    assert_eq!(after.published, before.published);
}

#[tokio::test]
async fn two_first_saves_at_once_make_one_row() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let (a, b) = tokio::join!(
        save_slug(&app, &cookie, tenant, "alex-and-sam"),
        save_slug(&app, &cookie, tenant, "sam-and-alex"),
    );
    assert_eq!(a.status, StatusCode::OK, "{:?}", a.body);
    assert_eq!(b.status, StatusCode::OK, "{:?}", b.body);
    assert_eq!(row_count(&app).await, 1);
}

/// Without a lock on the tenant, Postgres can reject one of two equal inserts: with a
/// unique violation on the `slug` index, or with a deadlock. This does not occur each time,
/// so the test has many rounds.
#[tokio::test]
async fn equal_first_saves_at_once_all_succeed() {
    const ROUNDS: usize = 100;
    let app = TestApp::spawn().await;
    let cookie = app.verified_user("alex@example.com").await;
    for round in 0..ROUNDS {
        let tenant = app.create_tenant(&cookie, "Alex & Sam").await;
        let slug = format!("alex-and-sam-{round}");
        let save = || save_slug(&app, &cookie, tenant, &slug);
        let (a, b, c, d) = tokio::join!(save(), save(), save(), save());
        for response in [a, b, c, d] {
            assert_eq!(
                response.status,
                StatusCode::OK,
                "round {round}: {:?}",
                response.body
            );
        }
    }
}

#[tokio::test]
async fn two_weddings_race_for_one_slug() {
    let app = TestApp::spawn().await;
    let (first, first_tenant) = wedding(&app, "alex@example.com").await;
    let (second, second_tenant) = wedding(&app, "eve@example.com").await;
    let (a, b) = tokio::join!(
        save_slug(&app, &first, first_tenant, "alex-and-sam"),
        save_slug(&app, &second, second_tenant, "alex-and-sam"),
    );
    let mut statuses = [a.status, b.status];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_eq!(row_count(&app).await, 1);
}

#[tokio::test]
async fn invalid_slug_gives_400() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let response = save_slug(&app, &cookie, tenant, "a_b").await;
    assert_eq!(response.status, StatusCode::BAD_REQUEST);
    assert_eq!(response.body, json!({ "error": "invalid_input" }));
    assert_eq!(row_count(&app).await, 0);
}

#[tokio::test]
async fn non_member_gets_404_on_site_routes() {
    let app = TestApp::spawn().await;
    let (_, tenant) = wedding(&app, "alex@example.com").await;
    let other = app.verified_user("eve@example.com").await;
    for response in [
        get_site(&app, &other, tenant).await,
        save_slug(&app, &other, tenant, "eve-and-kim").await,
        save_draft(&app, &other, tenant, &document("a"), &json!(NO_VERSION)).await,
        publish(&app, &other, tenant, &json!(NO_VERSION)).await,
    ] {
        assert_eq!(response.status, StatusCode::NOT_FOUND);
        assert_eq!(response.body, json!({ "error": "not_found" }));
    }
    assert_eq!(row_count(&app).await, 0);
}

#[tokio::test]
async fn unverified_user_gets_403_on_site_routes() {
    let app = TestApp::spawn().await;
    let signup = app
        .request(
            Method::POST,
            "/auth/signup",
            Some(json!({ "email": "alex@example.com", "password": "pw", "name": "Alex" })),
            None,
        )
        .await;
    let cookie = signup.session_cookie().unwrap();
    let tenant = Uuid::now_v7();
    for response in [
        get_site(&app, &cookie, tenant).await,
        save_slug(&app, &cookie, tenant, "alex-and-sam").await,
        save_draft(&app, &cookie, tenant, &document("a"), &json!(NO_VERSION)).await,
        publish(&app, &cookie, tenant, &json!(NO_VERSION)).await,
    ] {
        assert_eq!(response.status, StatusCode::FORBIDDEN);
        assert_eq!(response.body, json!({ "error": "email_not_verified" }));
    }
}

#[tokio::test]
async fn draft_save_changes_only_the_draft() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, site) = saved_site(&app).await;
    let before = row(&app, tenant).await.expect("a row");

    let response = save_draft(&app, &cookie, tenant, &document("new"), &site["updated_at"]).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let after = row(&app, tenant).await.expect("a row");
    assert_eq!(after.draft, document("new"));
    assert!(after.updated_at > before.updated_at);
    assert_eq!(date(&response.body["updated_at"]), after.updated_at);
    assert_eq!(response.body["published_at"], site["published_at"]);
    assert_eq!(after.published, before.published);
    assert_eq!(after.published_at, before.published_at);
    let read = get_site(&app, &cookie, tenant).await;
    assert_eq!(read.body["site"]["draft"], document("new"));
    assert_eq!(read.body["site"]["updated_at"], response.body["updated_at"]);
}

#[tokio::test]
async fn returned_version_works_for_the_next_save() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, site) = saved_site(&app).await;
    let first = save_draft(&app, &cookie, tenant, &document("a"), &site["updated_at"]).await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    let second = save_draft(
        &app,
        &cookie,
        tenant,
        &document("b"),
        &first.body["updated_at"],
    )
    .await;
    assert_eq!(second.status, StatusCode::OK, "{:?}", second.body);
}

#[tokio::test]
async fn old_version_gives_409() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, site) = saved_site(&app).await;
    save_draft(&app, &cookie, tenant, &document("a"), &site["updated_at"]).await;
    let before = row(&app, tenant).await.expect("a row");

    let response = save_draft(&app, &cookie, tenant, &document("b"), &site["updated_at"]).await;

    assert_eq!(response.status, StatusCode::CONFLICT);
    assert_eq!(response.body, json!({ "error": "draft_conflict" }));
    assert_eq!(row(&app, tenant).await, Some(before));
}

#[tokio::test]
async fn same_draft_with_an_old_version_is_ok() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, site) = saved_site(&app).await;
    let first = save_draft(&app, &cookie, tenant, &document("a"), &site["updated_at"]).await;
    let before = row(&app, tenant).await.expect("a row");

    let second = save_draft(&app, &cookie, tenant, &document("a"), &site["updated_at"]).await;

    assert_eq!(second.status, StatusCode::OK, "{:?}", second.body);
    assert_eq!(second.body, first.body);
    assert_eq!(row(&app, tenant).await, Some(before));
}

#[tokio::test]
async fn two_draft_saves_race() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, site) = saved_site(&app).await;
    let (first, second) = (document("a"), document("b"));
    let (a, b) = tokio::join!(
        save_draft(&app, &cookie, tenant, &first, &site["updated_at"]),
        save_draft(&app, &cookie, tenant, &second, &site["updated_at"]),
    );
    let mut statuses = [a.status, b.status];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
}

#[tokio::test]
async fn publish_copies_the_draft() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, site) = saved_site(&app).await;
    let saved = save_draft(&app, &cookie, tenant, &document("a"), &site["updated_at"]).await;
    let before = row(&app, tenant).await.expect("a row");

    let response = publish(&app, &cookie, tenant, &saved.body["updated_at"]).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let after = row(&app, tenant).await.expect("a row");
    assert_eq!(after.published.as_ref(), Some(&after.draft));
    assert_eq!(after.draft, document("a"));
    assert!(after.published_at > before.published_at);
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(response.body["updated_at"], saved.body["updated_at"]);
    assert_eq!(
        Some(date(&response.body["published_at"])),
        after.published_at
    );
}

#[tokio::test]
async fn publish_with_an_old_version_gives_409() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, site) = saved_site(&app).await;
    save_draft(&app, &cookie, tenant, &document("a"), &site["updated_at"]).await;
    let before = row(&app, tenant).await.expect("a row");

    let response = publish(&app, &cookie, tenant, &site["updated_at"]).await;

    assert_eq!(response.status, StatusCode::CONFLICT);
    assert_eq!(response.body, json!({ "error": "draft_conflict" }));
    assert_eq!(row(&app, tenant).await, Some(before));
}

#[tokio::test]
async fn slug_change_keeps_the_version() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, site) = saved_site(&app).await;
    save_slug(&app, &cookie, tenant, "sam-and-alex").await;
    let response = save_draft(&app, &cookie, tenant, &document("a"), &site["updated_at"]).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
}

#[tokio::test]
async fn bad_document_is_rejected() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, site) = saved_site(&app).await;
    let before = row(&app, tenant).await.expect("a row");
    let overhead = serde_json::to_vec(&document("")).unwrap().len();

    for (draft, status, error) in [
        (
            json!({ "schemaVersion": 2 }),
            StatusCode::BAD_REQUEST,
            "invalid_input",
        ),
        (
            document("a\u{0}b"),
            StatusCode::BAD_REQUEST,
            "invalid_input",
        ),
        (
            document(&"a".repeat(524_289 - overhead)),
            StatusCode::PAYLOAD_TOO_LARGE,
            "document_too_large",
        ),
        // The body is larger than the limit of the framework.
        (
            document(&"a".repeat(2 * 1024 * 1024)),
            StatusCode::BAD_REQUEST,
            "invalid_input",
        ),
    ] {
        let response = save_draft(&app, &cookie, tenant, &draft, &site["updated_at"]).await;
        assert_eq!(response.status, status);
        assert_eq!(response.body, json!({ "error": error }));
    }
    assert_eq!(row(&app, tenant).await, Some(before));
}

#[tokio::test]
async fn draft_and_publish_without_a_site() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    for response in [
        save_draft(&app, &cookie, tenant, &document("a"), &json!(NO_VERSION)).await,
        publish(&app, &cookie, tenant, &json!(NO_VERSION)).await,
    ] {
        assert_eq!(response.status, StatusCode::NOT_FOUND);
        assert_eq!(response.body, json!({ "error": "not_found" }));
    }
    assert_eq!(row_count(&app).await, 0);
}

/// Set the level `password` with the password `Sunflower`.
async fn lock_site(app: &TestApp, cookie: &str, tenant: Uuid) -> TestResponse {
    let body = json!({ "security_level": "password", "password": " Sunflower " });
    let response = save_settings(app, cookie, tenant, body).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    response
}

/// Each body gives `400 invalid_input`, and the row does not change.
async fn assert_rejected(app: &TestApp, cookie: &str, tenant: Uuid, bodies: &[Value]) {
    let before = row(app, tenant).await;
    for body in bodies {
        let response = save_settings(app, cookie, tenant, body.clone()).await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(response.body, json!({ "error": "invalid_input" }), "{body}");
    }
    assert_eq!(row(app, tenant).await, before);
}

#[tokio::test]
async fn password_level_needs_a_password() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, _) = saved_site(&app).await;
    let body = json!({ "security_level": "password" });
    assert_rejected(&app, &cookie, tenant, &[body]).await;
}

#[tokio::test]
async fn password_save_changes_only_the_security() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, _) = saved_site(&app).await;
    let before = row(&app, tenant).await.expect("a row");

    let response = lock_site(&app, &cookie, tenant).await;

    assert_eq!(response.body["security_level"], "password");
    assert_eq!(response.body["password"], "Sunflower");
    let after = row(&app, tenant).await.expect("a row");
    assert_eq!(after.security_level, SecurityLevel::Password);
    assert_eq!(after.password.as_deref(), Some("Sunflower"));
    assert_eq!(after.slug, before.slug);
    assert_eq!(after.draft, before.draft);
    assert_eq!(after.published, before.published);
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(after.published_at, before.published_at);
}

#[tokio::test]
async fn open_level_keeps_the_password() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, _) = saved_site(&app).await;
    lock_site(&app, &cookie, tenant).await;

    let body = json!({ "security_level": "open" });
    let open = save_settings(&app, &cookie, tenant, body).await;
    assert_eq!(open.status, StatusCode::OK, "{:?}", open.body);
    assert_eq!(open.body["security_level"], "open");
    assert_eq!(open.body["password"], "Sunflower");

    let body = json!({ "security_level": "password" });
    let locked = save_settings(&app, &cookie, tenant, body).await;
    assert_eq!(locked.status, StatusCode::OK, "{:?}", locked.body);
    assert_eq!(locked.body["password"], "Sunflower");
}

#[tokio::test]
async fn slug_save_keeps_the_security() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, _) = saved_site(&app).await;
    lock_site(&app, &cookie, tenant).await;

    let response = save_slug(&app, &cookie, tenant, "sam-and-alex").await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let site = row(&app, tenant).await.expect("a row");
    assert_eq!(site.slug, "sam-and-alex");
    assert_eq!(site.security_level, SecurityLevel::Password);
    assert_eq!(site.password.as_deref(), Some("Sunflower"));
}

#[tokio::test]
async fn slug_and_password_saves_at_once_keep_both() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, _) = saved_site(&app).await;
    let body = json!({ "security_level": "password", "password": "Sunflower" });

    let (a, b) = tokio::join!(
        save_slug(&app, &cookie, tenant, "sam-and-alex"),
        save_settings(&app, &cookie, tenant, body),
    );

    assert_eq!(a.status, StatusCode::OK, "{:?}", a.body);
    assert_eq!(b.status, StatusCode::OK, "{:?}", b.body);
    let site = row(&app, tenant).await.expect("a row");
    assert_eq!(site.slug, "sam-and-alex");
    assert_eq!(site.security_level, SecurityLevel::Password);
    assert_eq!(site.password.as_deref(), Some("Sunflower"));
}

#[tokio::test]
async fn pin_level_gives_400() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, _) = saved_site(&app).await;
    let body = json!({ "security_level": "pin", "password": "1234" });
    assert_rejected(&app, &cookie, tenant, &[body]).await;
}

#[tokio::test]
async fn unknown_level_gives_400() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, _) = saved_site(&app).await;
    let body = json!({ "security_level": "secret" });
    assert_rejected(&app, &cookie, tenant, &[body]).await;
}

#[tokio::test]
async fn bad_password_gives_400() {
    let app = TestApp::spawn().await;
    let (cookie, tenant, _) = saved_site(&app).await;
    let bodies = [
        json!({ "security_level": "password", "password": "   " }),
        json!({ "password": "a".repeat(101) }),
    ];
    assert_rejected(&app, &cookie, tenant, &bodies).await;
}

#[tokio::test]
async fn first_save_needs_a_slug() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let bodies = [json!({}), json!({ "security_level": "open" })];
    assert_rejected(&app, &cookie, tenant, &bodies).await;
    assert_eq!(row_count(&app).await, 0);
}

#[tokio::test]
async fn first_save_can_set_the_password() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let body = json!({ "slug": "alex-and-sam", "security_level": "password", "password": "x" });

    let response = save_settings(&app, &cookie, tenant, body).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let site = row(&app, tenant).await.expect("a row");
    assert_eq!(site.security_level, SecurityLevel::Password);
    assert_eq!(site.password.as_deref(), Some("x"));
}

#[tokio::test]
async fn the_database_rejects_the_level_pin() {
    let app = TestApp::spawn().await;
    saved_site(&app).await;
    let result = app
        .db
        .execute_unprepared("UPDATE sites SET security_level = 'pin'")
        .await;
    assert!(result.is_err());
}
