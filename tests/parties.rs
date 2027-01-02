mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use migration::{Migrator, MigratorTrait};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use serde_json::{Value, json};
use uuid::Uuid;

async fn list(app: &TestApp, cookie: &str, tenant: Uuid) -> TestResponse {
    let path = format!("/tenants/{tenant}/parties");
    app.request(Method::GET, &path, None, Some(cookie)).await
}

async fn create(app: &TestApp, cookie: &str, tenant: Uuid, parties: Value) -> TestResponse {
    let path = format!("/tenants/{tenant}/parties");
    let body = json!({ "parties": parties });
    app.request(Method::POST, &path, Some(body), Some(cookie))
        .await
}

async fn update(
    app: &TestApp,
    cookie: &str,
    tenant: Uuid,
    party: &str,
    body: Value,
) -> TestResponse {
    let path = format!("/tenants/{tenant}/parties/{party}");
    app.request(Method::PUT, &path, Some(body), Some(cookie))
        .await
}

async fn delete(app: &TestApp, cookie: &str, tenant: Uuid, party: &str) -> TestResponse {
    let path = format!("/tenants/{tenant}/parties/{party}");
    app.request(Method::DELETE, &path, None, Some(cookie)).await
}

fn guest(name: &str) -> Value {
    json!({ "name": name, "email": null, "phone": null, "tags": [], "plus_ones": [] })
}

fn plus_one(name: Option<&str>) -> Value {
    json!({ "name": name, "email": null, "phone": null, "tags": [] })
}

fn party(names: &[&str]) -> Value {
    let guests: Vec<Value> = names.iter().map(|name| guest(name)).collect();
    party_of(guests)
}

fn party_of(guests: Vec<Value>) -> Value {
    json!({ "name": null, "tags": [], "address": null, "guests": guests })
}

/// The guest names of each party.
fn names(body: &Value) -> Vec<Vec<String>> {
    body.as_array()
        .expect("a list of parties")
        .iter()
        .map(|party| {
            let guests = party["guests"].as_array().expect("guests");
            guests
                .iter()
                .map(|guest| guest["name"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect()
}

fn text(value: &Value) -> &str {
    value.as_str().expect("a string")
}

async fn count(app: &TestApp, table: &str) -> i64 {
    let sql = format!("SELECT count(*) AS n FROM {table}");
    let row = app
        .db
        .query_one_raw(Statement::from_string(DatabaseBackend::Postgres, sql))
        .await
        .expect("count rows")
        .expect("one row");
    row.try_get("", "n").expect("a number")
}

async fn wedding(app: &TestApp, email: &str) -> (String, Uuid) {
    let cookie = app.verified_user(email).await;
    let tenant = app.create_tenant(&cookie, "Alex & Sam").await;
    (cookie, tenant)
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
async fn list_is_empty_before_the_first_party() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let response = list(&app, &cookie, tenant).await;
    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(response.body, json!([]));
}

#[tokio::test]
async fn create_keeps_the_order_of_parties_and_guests() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let first = create(
        &app,
        &cookie,
        tenant,
        json!([party(&["Zed", "Amy"]), party(&["Bob"])]),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{:?}", first.body);
    assert_eq!(names(&first.body), [vec!["Zed", "Amy"], vec!["Bob"]]);
    let second = create(&app, &cookie, tenant, json!([party(&["Ann"])])).await;
    assert_eq!(second.status, StatusCode::CREATED);
    let read = list(&app, &cookie, tenant).await;
    assert_eq!(
        names(&read.body),
        [vec!["Zed", "Amy"], vec!["Bob"], vec!["Ann"]]
    );
}

#[tokio::test]
async fn create_cleans_the_fields() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let response = create(
        &app,
        &cookie,
        tenant,
        json!([{ "name": null, "tags": [], "address": "  ", "guests": [
            { "name": " John ", "email": " John@X.com ", "phone": " 07700 900123 ", "tags": [], "plus_ones": [] },
            { "name": "Amy", "email": " ", "phone": "", "tags": [], "plus_ones": [] },
        ] }]),
    )
    .await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    let saved = &response.body[0];
    assert_eq!(saved["address"], Value::Null);
    assert_eq!(saved["guests"][0]["name"], "John");
    assert_eq!(saved["guests"][0]["email"], "john@x.com");
    assert_eq!(saved["guests"][0]["phone"], "07700 900123");
    assert_eq!(saved["guests"][1]["email"], Value::Null);
    assert_eq!(saved["guests"][1]["phone"], Value::Null);
}

#[tokio::test]
async fn create_is_all_or_nothing() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let response = create(
        &app,
        &cookie,
        tenant,
        json!([party(&["John"]), party(&["  "])]),
    )
    .await;
    assert_invalid(&response, "blank name");
    assert_eq!(list(&app, &cookie, tenant).await.body, json!([]));
}

#[tokio::test]
async fn create_rejects_bad_input() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let one =
        |guest: Value| json!([{ "name": null, "tags": [], "address": null, "guests": [guest] }]);
    let cases = [
        ("no parties", json!([])),
        ("501 parties", Value::Array(vec![party(&["A"]); 501])),
        ("no guests", json!([party(&[])])),
        ("51 guests", json!([party(&["A"; 51])])),
        ("long name", json!([party(&[&"a".repeat(101)])])),
        (
            "bad email",
            one(
                json!({ "name": "A", "email": "john", "phone": null, "tags": [], "plus_ones": [] }),
            ),
        ),
        (
            "long phone",
            one(
                json!({ "name": "A", "email": null, "phone": "1".repeat(41), "tags": [], "plus_ones": [] }),
            ),
        ),
        (
            "long address",
            json!([{ "name": null, "tags": [], "address": "a".repeat(501), "guests": [guest("A")] }]),
        ),
        (
            "no email field",
            one(json!({ "name": "A", "phone": null, "tags": [], "plus_ones": [] })),
        ),
    ];
    for (label, parties) in cases {
        let response = create(&app, &cookie, tenant, parties).await;
        assert_invalid(&response, label);
    }
    assert_eq!(list(&app, &cookie, tenant).await.body, json!([]));
}

#[tokio::test]
async fn the_largest_create_saves() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let parties = Value::Array(vec![party(&["A"; 50]); 500]);
    let response = create(&app, &cookie, tenant, parties).await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    assert_eq!(count(&app, "guests").await, 25_000);
}

#[tokio::test]
async fn update_keeps_guest_ids() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = create(&app, &cookie, tenant, json!([party(&["John", "Amanda"])])).await;
    let party_id = text(&made.body[0]["id"]);
    let amanda = text(&made.body[0]["guests"][1]["id"]);
    let body = json!({ "name": null, "tags": [], "address": "1 High Street\nLeeds", "guests": [
        { "id": amanda, "name": "Amanda Smith", "email": null, "phone": null, "tags": [], "plus_ones": [] },
        { "id": null, "name": "Zoe", "email": null, "phone": null, "tags": [], "plus_ones": [] },
    ] });
    let response = update(&app, &cookie, tenant, party_id, body).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body["id"], party_id);
    assert_eq!(response.body["address"], "1 High Street\nLeeds");
    assert_eq!(response.body["guests"][0]["id"], amanda);
    assert_eq!(response.body["guests"][0]["name"], "Amanda Smith");
    assert_ne!(response.body["guests"][1]["id"], amanda);
    assert_eq!(
        list(&app, &cookie, tenant).await.body,
        json!([response.body])
    );
    assert_eq!(count(&app, "guests").await, 2);
}

#[tokio::test]
async fn update_rejects_a_wrong_guest_id() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = create(
        &app,
        &cookie,
        tenant,
        json!([party(&["John"]), party(&["Bob"])]),
    )
    .await;
    let party_id = text(&made.body[0]["id"]);
    let john = text(&made.body[0]["guests"][0]["id"]);
    let bob = text(&made.body[1]["guests"][0]["id"]);
    let unknown = Uuid::now_v7().to_string();
    let with = |id: &str| json!({ "id": id, "name": "X", "email": null, "phone": null, "tags": [], "plus_ones": [] });
    for (label, guests) in [
        ("other party", vec![with(bob)]),
        ("unknown", vec![with(&unknown)]),
        ("twice", vec![with(john), with(john)]),
    ] {
        let body = json!({ "name": null, "tags": [], "address": null, "guests": guests });
        let response = update(&app, &cookie, tenant, party_id, body).await;
        assert_invalid(&response, label);
    }
    assert_eq!(list(&app, &cookie, tenant).await.body, made.body);
}

#[tokio::test]
async fn update_needs_a_guest() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = create(&app, &cookie, tenant, json!([party(&["John"])])).await;
    let body = json!({ "name": null, "tags": [], "address": null, "guests": [] });
    let response = update(&app, &cookie, tenant, text(&made.body[0]["id"]), body).await;
    assert_invalid(&response, "no guests");
    assert_eq!(list(&app, &cookie, tenant).await.body, made.body);
}

#[tokio::test]
async fn delete_removes_the_party_and_its_guests() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = create(&app, &cookie, tenant, json!([party(&["John", "Amanda"])])).await;
    let party_id = text(&made.body[0]["id"]);
    let response = delete(&app, &cookie, tenant, party_id).await;
    assert_eq!(response.status, StatusCode::NO_CONTENT);
    assert_eq!(count(&app, "guests").await, 0);
    assert_not_found(&delete(&app, &cookie, tenant, party_id).await);
}

#[tokio::test]
async fn non_member_gets_404_on_party_routes() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = create(&app, &cookie, tenant, json!([party(&["John"])])).await;
    let party_id = text(&made.body[0]["id"]);
    let other = app.verified_user("eve@example.com").await;
    let body = json!({ "name": null, "tags": [], "address": null, "guests": [
        { "id": null, "name": "Eve", "email": null, "phone": null, "tags": [], "plus_ones": [] },
    ] });
    for response in [
        list(&app, &other, tenant).await,
        create(&app, &other, tenant, json!([party(&["Eve"])])).await,
        update(&app, &other, tenant, party_id, body).await,
        delete(&app, &other, tenant, party_id).await,
    ] {
        assert_not_found(&response);
    }
    assert_eq!(list(&app, &cookie, tenant).await.body, made.body);
}

#[tokio::test]
async fn a_party_of_a_different_wedding_gives_404() {
    let app = TestApp::spawn().await;
    let (cookie, first) = wedding(&app, "alex@example.com").await;
    let second = app.create_tenant(&cookie, "Kim & Jo").await;
    let made = create(&app, &cookie, first, json!([party(&["John"])])).await;
    let party_id = text(&made.body[0]["id"]);
    let body = json!({ "name": null, "tags": [], "address": null, "guests": [
        { "id": null, "name": "Eve", "email": null, "phone": null, "tags": [], "plus_ones": [] },
    ] });
    assert_not_found(&update(&app, &cookie, second, party_id, body).await);
    assert_not_found(&delete(&app, &cookie, second, party_id).await);
    assert_eq!(list(&app, &cookie, first).await.body, made.body);
    assert_eq!(list(&app, &cookie, second).await.body, json!([]));
}

#[tokio::test]
async fn no_session_gives_401() {
    let app = TestApp::spawn().await;
    let path = format!("/tenants/{}/parties", Uuid::now_v7());
    let response = app.request(Method::GET, &path, None, None).await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn each_new_party_gets_its_own_invite_token() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = create(
        &app,
        &cookie,
        tenant,
        json!([party(&["John"]), party(&["Amy"])]),
    )
    .await;
    let first = text(&made.body[0]["invite_token"]);
    let second = text(&made.body[1]["invite_token"]);
    assert_eq!(first.len(), 16);
    assert!(
        first
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
    assert_ne!(first, second);
    assert_eq!(list(&app, &cookie, tenant).await.body, made.body);
}

#[tokio::test]
async fn update_keeps_the_invite_token() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = create(&app, &cookie, tenant, json!([party(&["John"])])).await;
    let token = text(&made.body[0]["invite_token"]);
    let body = json!({ "name": null, "tags": [], "address": null, "guests": [
        { "id": null, "name": "Zoe", "email": null, "phone": null, "tags": [], "plus_ones": [] },
    ] });
    let response = update(&app, &cookie, tenant, text(&made.body[0]["id"]), body).await;
    assert_eq!(response.body["invite_token"], token);
}

#[tokio::test]
async fn the_migration_gives_a_token_to_each_old_party() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    // Remove the questions, the replies, the time zones, the events and the party names,
    // then the migration of the tokens.
    Migrator::down(&app.db, Some(6)).await.expect("down");
    app.db
        .execute_unprepared(&format!(
            "INSERT INTO parties (id, tenant_id) VALUES \
             (gen_random_uuid(), '{tenant}'), (gen_random_uuid(), '{tenant}')"
        ))
        .await
        .expect("old parties");

    Migrator::up(&app.db, None).await.expect("up");

    let body = list(&app, &cookie, tenant).await.body;
    let first = text(&body[0]["invite_token"]);
    let second = text(&body[1]["invite_token"]);
    assert_eq!(first.len(), 16);
    assert_ne!(first, second);
}

#[tokio::test]
async fn create_saves_names_tags_and_plus_ones() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let mut john = guest("John");
    john["plus_ones"] = json!([plus_one(None), plus_one(Some("Tom"))]);
    let mut smiths = party_of(vec![john, guest("Amanda")]);
    smiths["name"] = json!(" The Smiths ");
    smiths["tags"] = json!(["Family", "family"]);

    let made = create(&app, &cookie, tenant, json!([smiths])).await;

    assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);
    let body = list(&app, &cookie, tenant).await.body;
    assert_eq!(body, made.body);
    assert_eq!(body[0]["name"], "The Smiths");
    assert_eq!(body[0]["tags"], json!(["family"]));
    assert_eq!(names(&body), [vec!["John", "Amanda"]]);
    assert_eq!(body[0]["guests"][0]["plus_ones"][0]["name"], Value::Null);
    assert_eq!(body[0]["guests"][0]["plus_ones"][1]["name"], "Tom");
    assert_eq!(body[0]["guests"][1]["plus_ones"], json!([]));
    assert_eq!(count(&app, "guests").await, 4);
}

#[tokio::test]
async fn create_rejects_bad_tags_names_and_counts() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let with = |field: &str, value: Value| {
        let mut body = party(&["A"]);
        body[field] = value;
        body
    };
    let eleven: Vec<String> = (0..11).map(|n| format!("t{n}")).collect();
    let mut crowd = guest("A");
    crowd["plus_ones"] = Value::Array(vec![plus_one(None); 50]);
    let mut no_name = guest("A");
    no_name["name"] = Value::Null;
    let mut no_plus_ones = guest("A");
    no_plus_ones
        .as_object_mut()
        .expect("a guest")
        .remove("plus_ones");
    let mut no_tags = guest("A");
    no_tags.as_object_mut().expect("a guest").remove("tags");
    let cases = [
        ("empty tag", with("tags", json!([""]))),
        ("tag with a space", with("tags", json!(["a b"]))),
        ("tag with a comma", with("tags", json!(["a,b"]))),
        ("tag with a hash", with("tags", json!(["#a"]))),
        ("long tag", with("tags", json!(["a".repeat(41)]))),
        ("11 tags", with("tags", json!(eleven))),
        ("long party name", with("name", json!("a".repeat(101)))),
        ("host without a name", party_of(vec![no_name])),
        ("51 with plus ones", party_of(vec![crowd])),
        ("no plus_ones field", party_of(vec![no_plus_ones])),
        ("no tags field", party_of(vec![no_tags])),
    ];
    for (label, body) in cases {
        let response = create(&app, &cookie, tenant, json!([body])).await;
        assert_invalid(&response, label);
    }
    assert_eq!(list(&app, &cookie, tenant).await.body, json!([]));
}

/// A guest or a plus one of a saved party, as a `PUT` body.
fn saved(id: &Value, name: Option<&str>, plus_ones: Option<Vec<Value>>) -> Value {
    let mut body = json!({ "id": id, "name": name, "email": null, "phone": null, "tags": [] });
    if let Some(plus_ones) = plus_ones {
        body["plus_ones"] = Value::Array(plus_ones);
    }
    body
}

fn edit_of(guests: Vec<Value>) -> Value {
    json!({ "name": null, "tags": [], "address": null, "guests": guests })
}

/// John with this many TBC plus ones, and Amanda.
async fn john_and_amanda(app: &TestApp, cookie: &str, tenant: Uuid, extra: usize) -> Value {
    let mut john = guest("John");
    john["plus_ones"] = Value::Array(vec![plus_one(None); extra]);
    let body = json!([party_of(vec![john, guest("Amanda")])]);
    let made = create(app, cookie, tenant, body).await;
    assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);
    made.body[0].clone()
}

#[tokio::test]
async fn update_keeps_the_ids_of_plus_ones() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = john_and_amanda(&app, &cookie, tenant, 1).await;
    let john = &made["guests"][0]["id"];
    let tbc = &made["guests"][0]["plus_ones"][0]["id"];
    let amanda = &made["guests"][1]["id"];
    let mut body = edit_of(vec![
        saved(
            john,
            Some("John"),
            Some(vec![
                saved(tbc, Some("Tom"), None),
                saved(&Value::Null, None, None),
            ]),
        ),
        saved(amanda, Some("Amanda"), Some(vec![])),
    ]);
    body["name"] = json!("The Smiths");
    body["tags"] = json!(["Family"]);

    let response = update(&app, &cookie, tenant, text(&made["id"]), body).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body["name"], "The Smiths");
    assert_eq!(response.body["tags"], json!(["family"]));
    let plus_ones = &response.body["guests"][0]["plus_ones"];
    assert_eq!(plus_ones[0]["id"], *tbc);
    assert_eq!(plus_ones[0]["name"], "Tom");
    assert_eq!(plus_ones.as_array().expect("plus ones").len(), 2);
    assert_eq!(
        list(&app, &cookie, tenant).await.body,
        json!([response.body])
    );
    assert_eq!(count(&app, "guests").await, 4);
}

#[tokio::test]
async fn update_without_a_host_removes_its_plus_ones() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = john_and_amanda(&app, &cookie, tenant, 2).await;
    let amanda = &made["guests"][1]["id"];
    let body = edit_of(vec![saved(amanda, Some("Amanda"), Some(vec![]))]);

    let response = update(&app, &cookie, tenant, text(&made["id"]), body).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(count(&app, "guests").await, 1);
}

#[tokio::test]
async fn update_rejects_a_plus_one_in_a_wrong_place() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = john_and_amanda(&app, &cookie, tenant, 1).await;
    let john = &made["guests"][0]["id"];
    let tbc = &made["guests"][0]["plus_ones"][0]["id"];
    let amanda = &made["guests"][1]["id"];
    let one = |id: &Value| saved(id, None, None);
    let host = |id: &Value, name: &str, plus_ones| saved(id, Some(name), Some(plus_ones));
    let cases = [
        (
            "under a different host",
            vec![
                host(john, "John", vec![]),
                host(amanda, "Amanda", vec![one(tbc)]),
            ],
        ),
        ("as a host", vec![host(tbc, "Tom", vec![])]),
        (
            "a host as a plus one",
            vec![host(john, "John", vec![one(amanda)])],
        ),
        (
            "two times",
            vec![host(john, "John", vec![one(tbc), one(tbc)])],
        ),
        (
            "under a new host",
            vec![host(&Value::Null, "Zoe", vec![one(tbc)])],
        ),
    ];
    for (label, guests) in cases {
        let response = update(&app, &cookie, tenant, text(&made["id"]), edit_of(guests)).await;
        assert_invalid(&response, label);
    }
    assert_eq!(list(&app, &cookie, tenant).await.body, json!([made]));
}
