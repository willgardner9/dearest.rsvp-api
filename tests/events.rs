mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use serde_json::{Value, json};
use uuid::Uuid;

async fn wedding(app: &TestApp, email: &str) -> (String, Uuid) {
    let cookie = app.verified_user(email).await;
    let tenant = app.create_tenant(&cookie, "Alex & Sam").await;
    (cookie, tenant)
}

async fn list(app: &TestApp, cookie: &str, tenant: Uuid) -> TestResponse {
    let path = format!("/tenants/{tenant}/events");
    app.request(Method::GET, &path, None, Some(cookie)).await
}

async fn create(app: &TestApp, cookie: &str, tenant: Uuid, body: Value) -> TestResponse {
    let path = format!("/tenants/{tenant}/events");
    app.request(Method::POST, &path, Some(body), Some(cookie))
        .await
}

async fn update(app: &TestApp, cookie: &str, tenant: Uuid, id: &str, body: Value) -> TestResponse {
    let path = format!("/tenants/{tenant}/events/{id}");
    app.request(Method::PUT, &path, Some(body), Some(cookie))
        .await
}

async fn delete(app: &TestApp, cookie: &str, tenant: Uuid, id: &str) -> TestResponse {
    let path = format!("/tenants/{tenant}/events/{id}");
    app.request(Method::DELETE, &path, None, Some(cookie)).await
}

fn event(name: &str, date: Option<&str>, start_time: Option<&str>) -> Value {
    json!({ "name": name, "date": date, "start_time": start_time, "place": null, "note": null })
}

/// A valid event with one field changed.
fn with(field: &str, value: Value) -> Value {
    let mut body = event("Golf", None, None);
    body[field] = value;
    body
}

fn text(value: &Value) -> &str {
    value.as_str().expect("a string")
}

fn event_names(body: &Value) -> Vec<&str> {
    body.as_array()
        .expect("a list of events")
        .iter()
        .map(|event| text(&event["name"]))
        .collect()
}

fn assert_invalid(response: &TestResponse, label: &str) {
    assert_eq!(response.status, StatusCode::BAD_REQUEST, "{label}");
    assert_eq!(
        response.body,
        json!({ "error": "invalid_input" }),
        "{label}"
    );
}

fn assert_not_found(response: &TestResponse) {
    assert_eq!(response.status, StatusCode::NOT_FOUND);
    assert_eq!(response.body, json!({ "error": "not_found" }));
}

#[tokio::test]
async fn create_gives_the_event() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let body = json!({ "name": "Golf", "date": "2027-06-13", "start_time": "14:00",
        "place": "Links Club", "note": "Bring shoes" });
    let response = create(&app, &cookie, tenant, body.clone()).await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    let mut expected = body;
    expected["id"] = response.body["id"].clone();
    expected["guest_ids"] = json!([]);
    assert_eq!(response.body, expected);
    assert_eq!(list(&app, &cookie, tenant).await.body, json!([expected]));
}

#[tokio::test]
async fn create_cleans_the_fields() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let body = json!({ "name": " Golf ", "date": null, "start_time": null,
        "place": "  ", "note": "" });
    let response = create(&app, &cookie, tenant, body).await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    assert_eq!(response.body["name"], "Golf");
    assert_eq!(response.body["place"], Value::Null);
    assert_eq!(response.body["note"], Value::Null);
}

#[tokio::test]
async fn create_rejects_bad_input() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let cases = [
        ("blank name", with("name", json!("  "))),
        ("long name", with("name", json!("a".repeat(101)))),
        ("long place", with("place", json!("a".repeat(201)))),
        ("long note", with("note", json!("a".repeat(1001)))),
        ("early date", with("date", json!("1999-12-31"))),
        ("late date", with("date", json!("2101-01-01"))),
        ("bad time", with("start_time", json!("25:00"))),
        ("short time", with("start_time", json!("9:00"))),
        ("time with seconds", with("start_time", json!("14:00:00"))),
        (
            "no date field",
            json!({ "name": "Golf", "start_time": null, "place": null, "note": null }),
        ),
    ];
    for (label, body) in cases {
        assert_invalid(&create(&app, &cookie, tenant, body).await, label);
    }
    assert_eq!(list(&app, &cookie, tenant).await.body, json!([]));
}

#[tokio::test]
async fn list_orders_by_date_and_time() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    for body in [
        event("no date", None, None),
        event("next day", Some("2027-06-13"), None),
        event("no time", Some("2027-06-12"), None),
        event("17:00", Some("2027-06-12"), Some("17:00")),
        event("14:00", Some("2027-06-12"), Some("14:00")),
    ] {
        let response = create(&app, &cookie, tenant, body).await;
        assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    }
    let response = list(&app, &cookie, tenant).await;
    assert_eq!(
        event_names(&response.body),
        ["14:00", "17:00", "no time", "next day", "no date"]
    );
}

#[tokio::test]
async fn a_wedding_has_50_events_or_fewer() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    for _ in 0..50 {
        let response = create(&app, &cookie, tenant, event("Golf", None, None)).await;
        assert_eq!(response.status, StatusCode::CREATED);
    }
    let response = create(&app, &cookie, tenant, event("Golf", None, None)).await;
    assert_invalid(&response, "51st event");
}

#[tokio::test]
async fn update_changes_the_details() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = create(&app, &cookie, tenant, event("Golf", None, None)).await;
    let id = text(&made.body["id"]).to_owned();
    let body = event("Brunch", Some("2027-06-13"), Some("10:30"));
    let response = update(&app, &cookie, tenant, &id, body).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body["name"], "Brunch");
    assert_eq!(response.body["start_time"], "10:30");
    assert_eq!(
        list(&app, &cookie, tenant).await.body,
        json!([response.body])
    );
}

#[tokio::test]
async fn delete_removes_the_event() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = create(&app, &cookie, tenant, event("Golf", None, None)).await;
    let id = text(&made.body["id"]).to_owned();
    let response = delete(&app, &cookie, tenant, &id).await;
    assert_eq!(response.status, StatusCode::NO_CONTENT);
    assert_eq!(list(&app, &cookie, tenant).await.body, json!([]));
    assert_not_found(&delete(&app, &cookie, tenant, &id).await);
}

#[tokio::test]
async fn a_different_wedding_gets_404() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let (other_cookie, other_tenant) = wedding(&app, "sam@example.com").await;
    let made = create(&app, &cookie, tenant, event("Golf", None, None)).await;
    let id = text(&made.body["id"]).to_owned();

    let body = event("Golf", None, None);
    assert_not_found(&list(&app, &other_cookie, tenant).await);
    assert_not_found(&create(&app, &other_cookie, tenant, body.clone()).await);
    assert_not_found(&update(&app, &other_cookie, tenant, &id, body.clone()).await);
    assert_not_found(&delete(&app, &other_cookie, tenant, &id).await);
    assert_not_found(&update(&app, &other_cookie, other_tenant, &id, body).await);
    assert_not_found(&delete(&app, &other_cookie, other_tenant, &id).await);
    assert_eq!(
        event_names(&list(&app, &cookie, tenant).await.body),
        ["Golf"]
    );
}
