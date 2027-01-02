mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, TransactionTrait};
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
    json!({ "name": name, "date": date, "start_time": start_time, "time_zone": "Europe/London",
        "place": null, "note": null })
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
        "time_zone": "Europe/London", "place": "Links Club", "note": "Bring shoes" });
    let response = create(&app, &cookie, tenant, body.clone()).await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    let mut expected = body;
    expected["id"] = response.body["id"].clone();
    expected["guest_ids"] = json!([]);
    expected["questions"] = json!([]);
    assert_eq!(response.body, expected);
    assert_eq!(list(&app, &cookie, tenant).await.body, json!([expected]));
}

#[tokio::test]
async fn create_cleans_the_fields() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let body = json!({ "name": " Golf ", "date": null, "start_time": null,
        "time_zone": "Europe/London", "place": "  ", "note": "" });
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
            json!({ "name": "Golf", "start_time": null, "time_zone": "Europe/London",
                "place": null, "note": null }),
        ),
        (
            "no time zone field",
            json!({ "name": "Golf", "date": null, "start_time": null, "place": null,
                "note": null }),
        ),
        ("null time zone", with("time_zone", json!(null))),
        ("blank time zone", with("time_zone", json!(""))),
        ("city without area", with("time_zone", json!("London"))),
        (
            "unknown time zone",
            with("time_zone", json!("Europe/Nowhere")),
        ),
    ];
    for (label, body) in cases {
        assert_invalid(&create(&app, &cookie, tenant, body).await, label);
    }
    assert_eq!(list(&app, &cookie, tenant).await.body, json!([]));
}

#[tokio::test]
async fn an_event_keeps_its_time_zone() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let made = create(&app, &cookie, tenant, event("Golf", None, None)).await;
    assert_eq!(made.body["time_zone"], "Europe/London");
    let id = text(&made.body["id"]);
    let body = with("time_zone", json!("Asia/Tokyo"));
    let saved = update(&app, &cookie, tenant, id, body).await;
    assert_eq!(saved.body["time_zone"], "Asia/Tokyo");
    assert_eq!(list(&app, &cookie, tenant).await.body, json!([saved.body]));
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

fn guest(id: Option<&str>, name: &str, plus_ones: Value) -> Value {
    let mut body = json!({ "name": name, "email": null, "phone": null, "tags": [],
        "plus_ones": plus_ones });
    if let Some(id) = id {
        body["id"] = json!(id);
    } else {
        body["id"] = Value::Null;
    }
    body
}

fn plus_one(id: Option<&str>) -> Value {
    json!({ "id": id, "name": null, "email": null, "phone": null, "tags": [] })
}

fn party_body(guests: Value) -> Value {
    json!({ "name": null, "tags": [], "address": null, "guests": guests })
}

/// Add one party of the named guests. Give the party body of the response.
async fn add_party(app: &TestApp, cookie: &str, tenant: Uuid, names: &[&str]) -> Value {
    let guests: Vec<Value> = names
        .iter()
        .map(|name| {
            json!({ "name": name, "email": null, "phone": null, "tags": [], "plus_ones": [] })
        })
        .collect();
    let path = format!("/tenants/{tenant}/parties");
    let body = json!({ "parties": [party_body(json!(guests))] });
    let response = app
        .request(Method::POST, &path, Some(body), Some(cookie))
        .await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    response.body[0].clone()
}

async fn save_party(
    app: &TestApp,
    cookie: &str,
    tenant: Uuid,
    party: &Value,
    guests: Value,
) -> Value {
    let path = format!("/tenants/{tenant}/parties/{}", text(&party["id"]));
    let response = app
        .request(Method::PUT, &path, Some(party_body(guests)), Some(cookie))
        .await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    response.body
}

async fn new_event(app: &TestApp, cookie: &str, tenant: Uuid) -> String {
    let response = create(app, cookie, tenant, event("Golf", None, None)).await;
    text(&response.body["id"]).to_owned()
}

async fn invite(
    app: &TestApp,
    cookie: &str,
    tenant: Uuid,
    event_id: &str,
    add: &[&str],
    remove: &[&str],
) -> TestResponse {
    let path = format!("/tenants/{tenant}/events/{event_id}/invites");
    let body = json!({ "add": add, "remove": remove });
    app.request(Method::POST, &path, Some(body), Some(cookie))
        .await
}

/// The guest IDs of one event, as the list gives them.
async fn invited(app: &TestApp, cookie: &str, tenant: Uuid, event_id: &str) -> Vec<String> {
    let body = list(app, cookie, tenant).await.body;
    let found = body
        .as_array()
        .expect("a list")
        .iter()
        .find(|event| event["id"] == event_id)
        .expect("the event");
    found["guest_ids"]
        .as_array()
        .expect("IDs")
        .iter()
        .map(|id| text(id).to_owned())
        .collect()
}

#[tokio::test]
async fn invites_add_and_remove() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let party = add_party(&app, &cookie, tenant, &["John", "Amy"]).await;
    let (john, amy) = (
        text(&party["guests"][0]["id"]),
        text(&party["guests"][1]["id"]),
    );
    let id = new_event(&app, &cookie, tenant).await;

    let added = invite(&app, &cookie, tenant, &id, &[john, amy], &[]).await;
    assert_eq!(added.status, StatusCode::OK, "{:?}", added.body);
    assert_eq!(added.body["guest_ids"], json!([john, amy]));
    let removed = invite(&app, &cookie, tenant, &id, &[], &[john]).await;
    assert_eq!(removed.body["guest_ids"], json!([amy]));
    assert_eq!(invited(&app, &cookie, tenant, &id).await, [amy]);
}

#[tokio::test]
async fn invites_keep_the_other_ids() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let party = add_party(&app, &cookie, tenant, &["John", "Amy"]).await;
    let (john, amy) = (
        text(&party["guests"][0]["id"]),
        text(&party["guests"][1]["id"]),
    );
    let id = new_event(&app, &cookie, tenant).await;

    invite(&app, &cookie, tenant, &id, &[john], &[]).await;
    invite(&app, &cookie, tenant, &id, &[amy], &[]).await;

    assert_eq!(invited(&app, &cookie, tenant, &id).await, [john, amy]);
}

#[tokio::test]
async fn invites_ignore_a_repeat() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let party = add_party(&app, &cookie, tenant, &["John", "Amy"]).await;
    let (john, amy) = (
        text(&party["guests"][0]["id"]),
        text(&party["guests"][1]["id"]),
    );
    let id = new_event(&app, &cookie, tenant).await;
    invite(&app, &cookie, tenant, &id, &[john, john], &[]).await;

    let response = invite(&app, &cookie, tenant, &id, &[john], &[amy]).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body["guest_ids"], json!([john]));
}

#[tokio::test]
async fn invites_reject_an_unknown_guest() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let (other_cookie, other_tenant) = wedding(&app, "sam@example.com").await;
    let mine = add_party(&app, &cookie, tenant, &["John"]).await;
    let theirs = add_party(&app, &other_cookie, other_tenant, &["Amy"]).await;
    let john = text(&mine["guests"][0]["id"]);
    let amy = text(&theirs["guests"][0]["id"]);
    let id = new_event(&app, &cookie, tenant).await;

    let response = invite(&app, &cookie, tenant, &id, &[john, amy], &[]).await;

    assert_invalid(&response, "guest of a different wedding");
    assert!(invited(&app, &cookie, tenant, &id).await.is_empty());
}

#[tokio::test]
async fn invites_reject_add_and_remove_of_one_id() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let party = add_party(&app, &cookie, tenant, &["John"]).await;
    let john = text(&party["guests"][0]["id"]);
    let id = new_event(&app, &cookie, tenant).await;

    let response = invite(&app, &cookie, tenant, &id, &[john], &[john]).await;

    assert_invalid(&response, "add and remove");
}

#[tokio::test]
async fn invites_of_a_different_wedding_are_404() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let (other_cookie, other_tenant) = wedding(&app, "sam@example.com").await;
    let id = new_event(&app, &cookie, tenant).await;

    assert_not_found(&invite(&app, &other_cookie, tenant, &id, &[], &[]).await);
    assert_not_found(&invite(&app, &other_cookie, other_tenant, &id, &[], &[]).await);
}

#[tokio::test]
async fn a_new_plus_one_gets_the_invites_of_its_host() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let party = add_party(&app, &cookie, tenant, &["John"]).await;
    let john = text(&party["guests"][0]["id"]);
    let first = new_event(&app, &cookie, tenant).await;
    let second = new_event(&app, &cookie, tenant).await;
    let third = new_event(&app, &cookie, tenant).await;
    invite(&app, &cookie, tenant, &first, &[john], &[]).await;
    invite(&app, &cookie, tenant, &second, &[john], &[]).await;

    let guests = json!([guest(Some(john), "John", json!([plus_one(None)]))]);
    let saved = save_party(&app, &cookie, tenant, &party, guests).await;
    let extra = text(&saved["guests"][0]["plus_ones"][0]["id"]);

    assert_eq!(invited(&app, &cookie, tenant, &first).await, [john, extra]);
    assert_eq!(invited(&app, &cookie, tenant, &second).await, [john, extra]);
    assert!(invited(&app, &cookie, tenant, &third).await.is_empty());
}

#[tokio::test]
async fn a_removed_plus_one_invite_stays_removed() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let party = add_party(&app, &cookie, tenant, &["John"]).await;
    let john = text(&party["guests"][0]["id"]);
    let id = new_event(&app, &cookie, tenant).await;
    invite(&app, &cookie, tenant, &id, &[john], &[]).await;
    let guests = json!([guest(Some(john), "John", json!([plus_one(None)]))]);
    let saved = save_party(&app, &cookie, tenant, &party, guests).await;
    let extra = text(&saved["guests"][0]["plus_ones"][0]["id"]);
    invite(&app, &cookie, tenant, &id, &[], &[extra]).await;

    let guests = json!([guest(Some(john), "John", json!([plus_one(Some(extra))]))]);
    save_party(&app, &cookie, tenant, &party, guests).await;

    assert_eq!(invited(&app, &cookie, tenant, &id).await, [john]);
}

#[tokio::test]
async fn a_new_guest_has_no_invite() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let party = add_party(&app, &cookie, tenant, &["John"]).await;
    let john = text(&party["guests"][0]["id"]);
    let id = new_event(&app, &cookie, tenant).await;
    invite(&app, &cookie, tenant, &id, &[john], &[]).await;

    let guests = json!([
        guest(Some(john), "John", json!([])),
        guest(None, "Amy", json!([plus_one(None)])),
    ]);
    save_party(&app, &cookie, tenant, &party, guests).await;

    assert_eq!(invited(&app, &cookie, tenant, &id).await, [john]);
}

#[tokio::test]
async fn a_removed_guest_or_party_loses_its_invites() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let first = add_party(&app, &cookie, tenant, &["John", "Amy"]).await;
    let second = add_party(&app, &cookie, tenant, &["Bob"]).await;
    let john = text(&first["guests"][0]["id"]);
    let amy = text(&first["guests"][1]["id"]);
    let bob = text(&second["guests"][0]["id"]);
    let id = new_event(&app, &cookie, tenant).await;
    invite(&app, &cookie, tenant, &id, &[john, amy, bob], &[]).await;

    let guests = json!([guest(Some(john), "John", json!([]))]);
    save_party(&app, &cookie, tenant, &first, guests).await;
    let path = format!("/tenants/{tenant}/parties/{}", text(&second["id"]));
    app.request(Method::DELETE, &path, None, Some(&cookie))
        .await;

    assert_eq!(invited(&app, &cookie, tenant, &id).await, [john]);
}

// The next tests hold the locks of a second save in a transaction of their own. The
// wait gives the request time to stop at a lock.
const REACH_THE_LOCK: Duration = Duration::from_millis(500);

/// Lock one party, as a party save does first.
async fn lock_party(app: &TestApp, party_id: &str) -> DatabaseTransaction {
    let txn = app.db.begin().await.expect("begin");
    run(
        &txn,
        &format!("SELECT 1 FROM parties WHERE id = '{party_id}' FOR UPDATE"),
    )
    .await
    .expect("lock the party");
    txn
}

async fn run(txn: &DatabaseTransaction, sql: &str) -> Result<(), DbErr> {
    txn.execute_unprepared(sql).await.map(|_| ())
}

/// Lock the party, start an invite of its guest, then run `sql` in the transaction of
/// the party save. Both saves must succeed.
async fn invite_during_a_party_save(sql: impl FnOnce(&str, &str) -> String) {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let party = add_party(&app, &cookie, tenant, &["John"]).await;
    let john = text(&party["guests"][0]["id"]);
    let id = new_event(&app, &cookie, tenant).await;
    let txn = lock_party(&app, text(&party["id"])).await;
    let statement = sql(john, &id);
    let add = [john];

    let (response, ()) = tokio::join!(invite(&app, &cookie, tenant, &id, &add, &[]), async {
        tokio::time::sleep(REACH_THE_LOCK).await;
        run(&txn, &statement)
            .await
            .expect("the party save continues");
        txn.commit().await.expect("commit");
    });

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body["guest_ids"], json!([john]));
}

#[tokio::test]
async fn an_invite_and_a_guest_change_do_not_deadlock() {
    invite_during_a_party_save(|guest, _| {
        format!("UPDATE guests SET name = name WHERE id = '{guest}'")
    })
    .await;
}

#[tokio::test]
async fn an_invite_and_a_plus_one_copy_do_not_deadlock() {
    // The foreign key of a new invite takes this lock on the event.
    invite_during_a_party_save(|_, event| {
        format!("SELECT 1 FROM wedding_events WHERE id = '{event}' FOR KEY SHARE")
    })
    .await;
}

#[tokio::test]
async fn a_party_save_continues_when_a_member_deletes_an_event() {
    let app = TestApp::spawn().await;
    let (cookie, tenant) = wedding(&app, "alex@example.com").await;
    let party = add_party(&app, &cookie, tenant, &["John"]).await;
    let john = text(&party["guests"][0]["id"]);
    let id = new_event(&app, &cookie, tenant).await;
    invite(&app, &cookie, tenant, &id, &[john], &[]).await;
    let txn = app.db.begin().await.expect("begin");
    run(
        &txn,
        &format!("DELETE FROM wedding_events WHERE id = '{id}'"),
    )
    .await
    .expect("delete");

    let guests = json!([guest(Some(john), "John", json!([plus_one(None)]))]);
    let (saved, ()) = tokio::join!(save_party(&app, &cookie, tenant, &party, guests), async {
        tokio::time::sleep(REACH_THE_LOCK).await;
        txn.commit().await.expect("commit");
    });

    assert_eq!(saved["guests"][0]["plus_ones"].as_array().unwrap().len(), 1);
}
