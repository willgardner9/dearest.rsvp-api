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

/// A guest or a plus one of a `POST` body, with contact details and a tag.
fn detailed(name: Option<&str>) -> Value {
    json!({
        "name": name,
        "email": "a@example.com",
        "phone": "07700 900123",
        "tags": ["secret"],
    })
}

/// Add one party and give it back. The first guest brings `plus_ones`.
async fn add_party_with(
    app: &TestApp,
    cookie: &str,
    tenant: Uuid,
    names: &[&str],
    plus_ones: &[Option<&str>],
) -> Value {
    let mut guests: Vec<Value> = names.iter().map(|name| detailed(Some(name))).collect();
    for guest in &mut guests {
        guest["plus_ones"] = json!([]);
    }
    guests[0]["plus_ones"] = plus_ones.iter().map(|name| detailed(*name)).collect();
    let party = json!({
        "name": "Secret label",
        "tags": ["secret"],
        "address": "1 High Street",
        "guests": guests,
    });
    let response = app
        .request(
            Method::POST,
            &format!("/tenants/{tenant}/parties"),
            Some(json!({ "parties": [party] })),
            Some(cookie),
        )
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    response.body[0].clone()
}

/// Add one party with one TBC plus one.
async fn add_party(app: &TestApp, cookie: &str, tenant: Uuid, names: &[&str]) -> Value {
    add_party_with(app, cookie, tenant, names, &[None]).await
}

/// The party as a guest sees it: IDs and names only.
fn guest_view(party: &Value) -> Value {
    let names_only = |guest: &Value| json!({ "id": guest["id"], "name": guest["name"] });
    let guests: Vec<Value> = party["guests"]
        .as_array()
        .expect("guests")
        .iter()
        .map(|guest| {
            let mut view = names_only(guest);
            let plus_ones = guest["plus_ones"].as_array().expect("plus ones");
            view["plus_ones"] = plus_ones.iter().map(names_only).collect();
            view
        })
        .collect();
    json!({ "id": party["id"], "guests": guests })
}

fn invite_path(party: &Value) -> String {
    let token = party["invite_token"].as_str().expect("a token");
    format!("{SITE_PATH}/invites/{token}")
}

async fn lookup(app: &TestApp, name: &str) -> common::TestResponse {
    app.internal_post(
        &format!("{SITE_PATH}/party-lookup"),
        json!({ "name": name }),
    )
    .await
}

#[tokio::test]
async fn an_invite_link_gives_its_party_without_contact_details() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    let party = add_party(&app, &cookie, tenant, &["John Smith", "Amanda Smith"]).await;
    add_party(&app, &cookie, tenant, &["Priya Patel"]).await;

    let response = app.internal_get(&invite_path(&party)).await;

    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.body, guest_view(&party));
}

#[tokio::test]
async fn an_unknown_token_gives_404() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    add_party(&app, &cookie, tenant, &["John Smith"]).await;
    let response = app
        .internal_get(&format!("{SITE_PATH}/invites/nothing"))
        .await;
    assert_not_found(response.status, &response.body);
}

#[tokio::test]
async fn a_token_of_a_different_wedding_gives_404() {
    let app = TestApp::spawn().await;
    site(&app).await;
    let cookie = app.verified_user("eve@example.com").await;
    let tenant = app.create_tenant(&cookie, "Eve & Kim").await;
    let party = add_party(&app, &cookie, tenant, &["John Smith"]).await;
    let response = app.internal_get(&invite_path(&party)).await;
    assert_not_found(response.status, &response.body);
}

#[tokio::test]
async fn lookup_ignores_capitals_accents_and_spaces() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    let party = add_party(&app, &cookie, tenant, &["Zoë  O'Brien", "Sam Lee"]).await;

    let response = lookup(&app, "  zoe o’BRIEN ").await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body, json!([guest_view(&party)]));
}

#[tokio::test]
async fn lookup_gives_each_party_with_the_name() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    let first = add_party(&app, &cookie, tenant, &["John Smith"]).await;
    let second = add_party(&app, &cookie, tenant, &["John Smith", "Amy"]).await;
    let response = lookup(&app, "John Smith").await;
    assert_eq!(
        response.body,
        json!([guest_view(&first), guest_view(&second)])
    );
}

#[tokio::test]
async fn lookup_matches_a_named_plus_one_but_not_a_tbc_one() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    let plus_ones = [Some("Tom Lee"), None];
    let party = add_party_with(&app, &cookie, tenant, &["Sam Lee"], &plus_ones).await;

    assert_eq!(
        lookup(&app, "Tom Lee").await.body,
        json!([guest_view(&party)])
    );
    for name in ["TBC", "", "Secret label"] {
        assert_eq!(lookup(&app, name).await.body, json!([]), "{name:?}");
    }
}

#[tokio::test]
async fn lookup_gives_no_part_match() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    add_party(&app, &cookie, tenant, &["John Smith"]).await;
    for name in ["John", "Smith", "John Smit", "", "   "] {
        let response = lookup(&app, name).await;
        assert_eq!(response.status, StatusCode::OK, "{name:?}");
        assert_eq!(response.body, json!([]), "{name:?}");
    }
}

#[tokio::test]
async fn lookup_stays_in_the_wedding_of_the_site() {
    let app = TestApp::spawn().await;
    site(&app).await;
    let cookie = app.verified_user("eve@example.com").await;
    let tenant = app.create_tenant(&cookie, "Eve & Kim").await;
    add_party(&app, &cookie, tenant, &["John Smith"]).await;
    assert_eq!(lookup(&app, "John Smith").await.body, json!([]));
}

#[tokio::test]
async fn an_unpublished_site_has_no_party_routes() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = site(&app).await;
    let party = add_party(&app, &cookie, tenant, &["John Smith"]).await;
    execute(&app, "UPDATE sites SET published = NULL").await;

    let by_link = app.internal_get(&invite_path(&party)).await;
    assert_not_found(by_link.status, &by_link.body);
    let by_name = lookup(&app, "John Smith").await;
    assert_not_found(by_name.status, &by_name.body);
}
