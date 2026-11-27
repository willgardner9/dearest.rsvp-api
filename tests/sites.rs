mod common;

use axum::http::{Method, StatusCode};
use chrono::DateTime;
use common::{TestApp, TestResponse};
use dearest::entities::sites::{self, SecurityLevel};
use sea_orm::{EntityTrait, PaginatorTrait};
use serde_json::json;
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
    ] {
        assert_eq!(response.status, StatusCode::FORBIDDEN);
        assert_eq!(response.body, json!({ "error": "email_not_verified" }));
    }
}
