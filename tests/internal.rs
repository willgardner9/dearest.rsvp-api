//! The internal port. The `sites` server reads a published site on it.
mod common;

use axum::http::{Method, StatusCode};
use common::TestApp;
use dearest::entities::sites;
use sea_orm::{ConnectionTrait, EntityTrait};
use serde_json::{Value, json};
use uuid::Uuid;

const SITE_PATH: &str = "/internal/sites/alex-and-sam";

async fn save_slug(app: &TestApp, cookie: &str, tenant: Uuid, slug: &str) {
    let response = app
        .request(
            Method::PUT,
            &format!("/tenants/{tenant}/site/settings"),
            Some(json!({ "slug": slug })),
            Some(cookie),
        )
        .await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
}

/// A verified user and a wedding with the site `alex-and-sam`.
async fn site(app: &TestApp) -> (String, Uuid) {
    let cookie = app.verified_user("alex@example.com").await;
    let tenant = app.create_tenant(&cookie, "Alex & Sam").await;
    save_slug(app, &cookie, tenant, "alex-and-sam").await;
    (cookie, tenant)
}

async fn row(app: &TestApp, tenant: Uuid) -> sites::Model {
    sites::Entity::find_by_id(tenant)
        .one(&app.db)
        .await
        .unwrap()
        .expect("a row")
}

async fn execute(app: &TestApp, sql: &str) {
    let result = app.db.execute_unprepared(sql).await.unwrap();
    assert_eq!(result.rows_affected(), 1, "{sql}");
}

fn assert_not_found(status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, &json!({ "error": "not_found" }));
}

#[tokio::test]
async fn published_site_body() {
    let app = TestApp::spawn().await;
    let (_, tenant) = site(&app).await;
    let stored = row(&app, tenant).await;

    let response = app.internal_get(SITE_PATH).await;

    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(
        response.body,
        json!({
            "document": stored.published.expect("a published document"),
            "published_at": stored.published_at.expect("a publish date"),
            "security_level": "open",
            "password": null,
            "name": "Alex & Sam",
            "wedding_date": null,
        })
    );
}

#[tokio::test]
async fn gives_the_wedding_date_without_a_publish() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    let before = app.internal_get(SITE_PATH).await;
    assert_eq!(before.status, StatusCode::OK);

    let saved = app
        .request(
            Method::PUT,
            &format!("/tenants/{tenant}"),
            Some(json!({ "name": "Sam & Alex", "wedding_date": "2027-06-12" })),
            Some(&cookie),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{:?}", saved.body);

    let after = app.internal_get(SITE_PATH).await;
    assert_eq!(after.status, StatusCode::OK);
    assert_eq!(after.body["name"], "Sam & Alex");
    assert_eq!(after.body["wedding_date"], "2027-06-12");
    assert_eq!(after.body["published_at"], before.body["published_at"]);
}

#[tokio::test]
async fn password_site_gives_the_password() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    let saved = app
        .request(
            Method::PUT,
            &format!("/tenants/{tenant}/site/settings"),
            Some(json!({ "security_level": "password", "password": "Sunflower" })),
            Some(&cookie),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{:?}", saved.body);

    let response = app.internal_get(SITE_PATH).await;

    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.body["security_level"], "password");
    assert_eq!(response.body["password"], "Sunflower");
}

#[tokio::test]
async fn returns_the_published_document_not_the_draft() {
    let app = TestApp::spawn().await;
    site(&app).await;
    let before = app.internal_get(SITE_PATH).await;
    assert_eq!(before.status, StatusCode::OK);

    execute(
        &app,
        r#"UPDATE sites SET draft = '{"schemaVersion": 1, "theme": {}, "pages": []}'"#,
    )
    .await;

    let after = app.internal_get(SITE_PATH).await;
    assert_eq!(after.status, StatusCode::OK);
    assert_eq!(after.body, before.body);
}

#[tokio::test]
async fn draft_is_private_until_publish() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    let before = app.internal_get(SITE_PATH).await;
    assert_eq!(before.status, StatusCode::OK);
    let draft = json!({ "schemaVersion": 1, "theme": {}, "pages": [] });
    let version = row(&app, tenant).await.updated_at;

    let saved = app
        .request(
            Method::PUT,
            &format!("/tenants/{tenant}/site/draft"),
            Some(json!({ "draft": draft, "updated_at": version })),
            Some(&cookie),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{:?}", saved.body);
    let private = app.internal_get(SITE_PATH).await;
    assert_eq!(private.body, before.body);

    let published = app
        .request(
            Method::POST,
            &format!("/tenants/{tenant}/site/publish"),
            Some(json!({ "updated_at": saved.body["updated_at"] })),
            Some(&cookie),
        )
        .await;
    assert_eq!(published.status, StatusCode::OK, "{:?}", published.body);
    let public = app.internal_get(SITE_PATH).await;
    assert_eq!(public.body["document"], draft);
}

#[tokio::test]
async fn unknown_slug_gives_404() {
    let app = TestApp::spawn().await;
    site(&app).await;
    let response = app.internal_get("/internal/sites/eve-and-kim").await;
    assert_not_found(response.status, &response.body);
}

#[tokio::test]
async fn unpublished_site_gives_404() {
    let app = TestApp::spawn().await;
    site(&app).await;
    execute(&app, "UPDATE sites SET published = NULL").await;
    let response = app.internal_get(SITE_PATH).await;
    assert_not_found(response.status, &response.body);
}

#[tokio::test]
async fn old_slug_gives_404_after_a_change() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    save_slug(&app, &cookie, tenant, "sam-and-alex").await;

    let old = app.internal_get(SITE_PATH).await;
    assert_not_found(old.status, &old.body);
    let new = app.internal_get("/internal/sites/sam-and-alex").await;
    assert_eq!(new.status, StatusCode::OK, "{:?}", new.body);
}

#[tokio::test]
async fn public_app_has_no_internal_route() {
    let app = TestApp::spawn().await;
    let (cookie, _) = site(&app).await;
    for cookie in [None, Some(cookie.as_str())] {
        let response = app.request(Method::GET, SITE_PATH, None, cookie).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND);
        // No route matched, so the body is empty.
        assert_eq!(response.body, Value::Null);
    }
}

#[tokio::test]
async fn internal_app_has_no_public_route() {
    let app = TestApp::spawn().await;
    let response = app.internal_get("/health").await;
    assert_eq!(response.status, StatusCode::NOT_FOUND);
}
