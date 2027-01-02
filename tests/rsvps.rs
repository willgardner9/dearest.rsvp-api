//! The replies of a party. The `sites` server reads and saves them on the internal port.
//! A member reads the replies of one event.
mod common;

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, Statement, TransactionTrait};
use serde_json::{Value, json};
use uuid::Uuid;

/// A verified user and a wedding with the published site `alex-and-sam`.
struct Wedding {
    app: TestApp,
    cookie: String,
    tenant: Uuid,
}

async fn wedding() -> Wedding {
    let app = TestApp::spawn().await;
    let cookie = app.verified_user("alex@example.com").await;
    let tenant = app.create_tenant(&cookie, "Alex & Sam").await;
    // The first save of the settings publishes the site.
    let response = app
        .request(
            Method::PUT,
            &format!("/tenants/{tenant}/site/settings"),
            Some(json!({ "slug": "alex-and-sam" })),
            Some(&cookie),
        )
        .await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    Wedding {
        app,
        cookie,
        tenant,
    }
}

impl Wedding {
    /// Send a request of the member and check the status.
    async fn member(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        status: StatusCode,
    ) -> Value {
        let path = format!("/tenants/{}{path}", self.tenant);
        let response = self
            .app
            .request(method, &path, body, Some(&self.cookie))
            .await;
        assert_eq!(response.status, status, "{:?}", response.body);
        response.body
    }

    async fn add_party(&self, guests: Value) -> Value {
        let party = json!({ "name": "Secret label", "tags": ["secrettag"],
            "address": "1 High Street", "guests": guests });
        let body = json!({ "parties": [party] });
        let made = self
            .member(Method::POST, "/parties", Some(body), StatusCode::CREATED)
            .await;
        made[0].clone()
    }

    /// John Smith with a plus one whose name is not known, and Priya Patel.
    async fn smiths(&self) -> Smiths {
        let mut john = guest("John Smith");
        john["plus_ones"] = json!([
            { "name": null, "email": null, "phone": null, "tags": [] }
        ]);
        let party = self.add_party(json!([john, guest("Priya Patel")])).await;
        Smiths {
            party: id(&party),
            john: id(&party["guests"][0]),
            extra: id(&party["guests"][0]["plus_ones"][0]),
            priya: id(&party["guests"][1]),
        }
    }

    async fn event(&self, name: &str, date: Option<&str>, invite: &[&str]) -> String {
        let body = json!({ "name": name, "date": date, "start_time": "10:00",
            "time_zone": "Europe/London", "place": null, "note": null });
        let made = self
            .member(Method::POST, "/events", Some(body), StatusCode::CREATED)
            .await;
        let event = id(&made);
        self.invite(&event, invite, &[]).await;
        event
    }

    async fn invite(&self, event: &str, add: &[&str], remove: &[&str]) {
        let path = format!("/events/{event}/invites");
        let body = json!({ "add": add, "remove": remove });
        self.member(Method::POST, &path, Some(body), StatusCode::OK)
            .await;
    }

    /// Replace the questions of an event and give them as the API returns them.
    async fn questions(&self, event: &str, questions: Value) -> Value {
        let path = format!("/events/{event}/questions");
        let body = json!({ "questions": questions });
        let saved = self
            .member(Method::PUT, &path, Some(body), StatusCode::OK)
            .await;
        saved["questions"].clone()
    }

    async fn get(&self, party: &str) -> TestResponse {
        self.app.internal_get(&rsvp_path(party)).await
    }

    async fn put(&self, party: &str, body: Value) -> TestResponse {
        self.app.internal_put(&rsvp_path(party), body).await
    }

    async fn reply_count(&self) -> i64 {
        self.count("rsvps").await
    }

    async fn count(&self, table: &str) -> i64 {
        let sql = format!("SELECT count(*) AS n FROM {table}");
        self.app
            .db
            .query_one_raw(Statement::from_string(DatabaseBackend::Postgres, sql))
            .await
            .expect("count the rows")
            .expect("a row")
            .try_get("", "n")
            .expect("a count")
    }
}

struct Smiths {
    party: String,
    john: String,
    extra: String,
    priya: String,
}

fn guest(name: &str) -> Value {
    json!({ "name": name, "email": "secret@example.com", "phone": "07700 900123",
        "tags": ["secrettag"], "plus_ones": [] })
}

fn id(value: &Value) -> String {
    value["id"].as_str().expect("an ID").to_owned()
}

fn rsvp_path(party: &str) -> String {
    format!("/internal/sites/alex-and-sam/parties/{party}/rsvp")
}

fn reply(event: &str, guest: &str, attending: bool) -> Value {
    json!({ "event_id": event, "guest_id": guest, "attending": attending, "answers": {} })
}

/// The reply of a guest who comes, with an answer to each question of `answers`.
fn coming(event: &str, guest: &str, answers: &[(&str, &str)]) -> Value {
    let mut reply = reply(event, guest, true);
    for (question, value) in answers {
        reply["answers"][*question] = json!(value);
    }
    reply
}

fn written(label: &str, required: bool) -> Value {
    json!({ "id": null, "kind": "text", "label": label, "required": required, "options": [] })
}

fn choice(label: &str, required: bool, options: &[&str]) -> Value {
    let options: Vec<Value> = options
        .iter()
        .map(|label| json!({ "id": null, "label": label }))
        .collect();
    json!({ "id": null, "kind": "choice", "label": label, "required": required,
        "options": options })
}

fn problem(event: &str, guest: &str, question: &str, code: &str) -> Value {
    json!({ "event_id": event, "guest_id": guest, "question_id": question, "code": code })
}

fn replies(replies: Value) -> Value {
    json!({ "replies": replies, "plus_one_names": [] })
}

fn names(plus_one_names: Value) -> Value {
    json!({ "replies": [], "plus_one_names": plus_one_names })
}

/// One guest of one event in a response.
fn person<'a>(response: &'a TestResponse, event: &str, guest: &str) -> &'a Value {
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let events = response.body["events"].as_array().expect("events");
    let found = events
        .iter()
        .find(|item| item["id"] == event)
        .expect("the event");
    let people = found["people"].as_array().expect("people");
    people
        .iter()
        .find(|item| item["guest_id"] == guest)
        .expect("the person")
}

fn attending(response: &TestResponse, event: &str, guest: &str) -> Value {
    person(response, event, guest)["attending"].clone()
}

fn answers(response: &TestResponse, event: &str, guest: &str) -> Value {
    person(response, event, guest)["answers"].clone()
}

fn assert_problems(response: &TestResponse, problems: Value) {
    assert_eq!(
        response.status,
        StatusCode::BAD_REQUEST,
        "{:?}",
        response.body
    );
    assert_eq!(
        response.body,
        json!({ "error": "invalid_reply", "problems": problems })
    );
}

fn assert_error(response: &TestResponse, status: StatusCode, code: &str) {
    assert_eq!(response.status, status, "{:?}", response.body);
    assert_eq!(response.body, json!({ "error": code }));
}

fn assert_changed(response: &TestResponse) {
    assert_error(response, StatusCode::CONFLICT, "rsvp_changed");
}

#[tokio::test]
async fn the_party_gets_only_its_events() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    w.event("Dinner", None, &[]).await;

    let response = w.get(&s.party).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let events = response.body["events"].as_array().expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["id"], golf);
    assert_eq!(
        events[0]["people"],
        json!([{ "guest_id": s.john, "name": "John Smith", "plus_one_of": null,
            "attending": null, "answers": {} }])
    );
}

#[tokio::test]
async fn events_and_people_have_their_order() {
    let w = wedding().await;
    let s = w.smiths().await;
    let all = [s.priya.as_str(), &s.extra, &s.john];
    let late = w.event("Dinner", Some("2027-06-14"), &all).await;
    let none = w.event("Party", None, &[&s.john]).await;
    let early = w.event("Golf", Some("2027-06-13"), &all).await;

    let response = w.get(&s.party).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body["party_id"], s.party);
    assert_eq!(response.body["names"], json!(["John Smith", "Priya Patel"]));
    let events = response.body["events"].as_array().expect("events");
    let ids: Vec<&Value> = events.iter().map(|event| &event["id"]).collect();
    assert_eq!(ids, [&json!(early), &json!(late), &json!(none)]);
    assert_eq!(
        events[0],
        json!({ "id": early, "name": "Golf", "date": "2027-06-13", "start_time": "10:00",
            "time_zone": "Europe/London", "place": null, "note": null, "questions": [],
            "people": [
                { "guest_id": s.john, "name": "John Smith", "plus_one_of": null,
                    "attending": null, "answers": {} },
                { "guest_id": s.extra, "name": null, "plus_one_of": "John Smith",
                    "attending": null, "answers": {} },
                { "guest_id": s.priya, "name": "Priya Patel", "plus_one_of": null,
                    "attending": null, "answers": {} },
            ] })
    );
}

#[tokio::test]
async fn a_party_without_an_invite_gets_no_event() {
    let w = wedding().await;
    let s = w.smiths().await;
    w.event("Golf", None, &[]).await;

    let response = w.get(&s.party).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(
        response.body,
        json!({ "party_id": s.party, "names": ["John Smith", "Priya Patel"], "events": [] })
    );
}

#[tokio::test]
async fn the_response_has_no_contact_details() {
    let w = wedding().await;
    let s = w.smiths().await;
    w.event("Golf", None, &[&s.john]).await;

    let response = w.get(&s.party).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let text = response.body.to_string();
    for value in [
        "secret@example.com",
        "07700 900123",
        "1 High Street",
        "secrettag",
        "Secret label",
    ] {
        assert!(!text.contains(value), "{value}");
    }
}

#[tokio::test]
async fn a_reply_is_saved_and_can_change() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;

    for value in [true, false] {
        let body = replies(json!([reply(&golf, &s.john, value)]));
        let saved = w.put(&s.party, body).await;
        assert_eq!(attending(&saved, &golf, &s.john), value);
        assert_eq!(attending(&w.get(&s.party).await, &golf, &s.john), value);
    }
    assert_eq!(w.reply_count().await, 1);
}

#[tokio::test]
async fn a_save_keeps_the_other_replies() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john, &s.priya]).await;

    w.put(&s.party, replies(json!([reply(&golf, &s.john, true)])))
        .await;
    let saved = w
        .put(&s.party, replies(json!([reply(&golf, &s.priya, false)])))
        .await;

    assert_eq!(attending(&saved, &golf, &s.john), true);
    assert_eq!(attending(&saved, &golf, &s.priya), false);
}

#[tokio::test]
async fn a_guest_names_a_plus_one() {
    let w = wedding().await;
    let s = w.smiths().await;
    w.event("Golf", None, &[&s.extra]).await;

    for (sent, kept) in [(" Mary Jones ", json!("Mary Jones")), ("  ", Value::Null)] {
        let body = names(json!([{ "guest_id": s.extra, "name": sent }]));
        let saved = w.put(&s.party, body).await;

        assert_eq!(saved.status, StatusCode::OK, "{:?}", saved.body);
        assert_eq!(saved.body["events"][0]["people"][0]["name"], kept);
        let parties = w
            .member(Method::GET, "/parties", None, StatusCode::OK)
            .await;
        assert_eq!(parties[0]["guests"][0]["plus_ones"][0]["name"], kept);
    }
}

#[tokio::test]
async fn a_guest_cannot_rename_a_host() {
    let w = wedding().await;
    let s = w.smiths().await;

    let body = names(json!([{ "guest_id": s.john, "name": "Mary Jones" }]));
    let response = w.put(&s.party, body).await;

    assert_changed(&response);
    let after = w.get(&s.party).await;
    assert_eq!(after.body["names"], json!(["John Smith", "Priya Patel"]));
}

#[tokio::test]
async fn a_reply_without_an_invite_changes_nothing() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let other = w.add_party(json!([guest("Bob")])).await;
    let bob = id(&other["guests"][0]);
    w.invite(&golf, &[&bob], &[]).await;
    let unknown = Uuid::now_v7().to_string();

    // No invite, a guest of a different party, and an unknown event.
    for bad in [
        reply(&golf, &s.priya, true),
        reply(&golf, &bob, true),
        reply(&unknown, &s.john, true),
    ] {
        let mut body = replies(json!([reply(&golf, &s.john, true), bad]));
        body["plus_one_names"] = json!([{ "guest_id": s.extra, "name": "Mary" }]);

        assert_changed(&w.put(&s.party, body).await);
        assert_eq!(w.reply_count().await, 0);
    }
}

#[tokio::test]
async fn a_repeated_pair_is_invalid() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john, &s.extra]).await;
    let name = json!({ "guest_id": s.extra, "name": "Mary" });

    for body in [
        replies(json!([
            reply(&golf, &s.john, true),
            reply(&golf, &s.john, false)
        ])),
        names(json!([name.clone(), name])),
        names(json!([{ "guest_id": s.extra, "name": "a".repeat(101) }])),
    ] {
        let response = w.put(&s.party, body).await;
        assert_error(&response, StatusCode::BAD_REQUEST, "invalid_input");
    }
    assert_eq!(w.reply_count().await, 0);
}

#[tokio::test]
async fn a_party_of_a_different_wedding_is_404() {
    let w = wedding().await;
    let cookie = w.app.verified_user("eve@example.com").await;
    let tenant = w.app.create_tenant(&cookie, "Eve & Kim").await;
    let other = Wedding {
        app: w.app,
        cookie,
        tenant,
    };
    let s = other.smiths().await;

    for party in [s.party.as_str(), "nothing"] {
        let response = other.get(party).await;
        assert_error(&response, StatusCode::NOT_FOUND, "not_found");
        let response = other.put(party, replies(json!([]))).await;
        assert_error(&response, StatusCode::NOT_FOUND, "not_found");
    }
}

#[tokio::test]
async fn an_unpublished_site_has_no_rsvp() {
    let w = wedding().await;
    let s = w.smiths().await;
    w.app
        .db
        .execute_unprepared("UPDATE sites SET published = NULL")
        .await
        .expect("unpublish");

    let response = w.get(&s.party).await;
    assert_error(&response, StatusCode::NOT_FOUND, "not_found");
    let response = w.put(&s.party, replies(json!([]))).await;
    assert_error(&response, StatusCode::NOT_FOUND, "not_found");
}

#[tokio::test]
async fn a_removed_invite_deletes_the_reply() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    w.put(&s.party, replies(json!([reply(&golf, &s.john, true)])))
        .await;
    assert_eq!(w.reply_count().await, 1);

    w.invite(&golf, &[], &[&s.john]).await;
    w.invite(&golf, &[&s.john], &[]).await;

    assert_eq!(
        attending(&w.get(&s.party).await, &golf, &s.john),
        Value::Null
    );
}

#[tokio::test]
async fn a_deleted_guest_or_event_deletes_the_reply() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let dinner = w.event("Dinner", None, &[&s.priya]).await;
    let body = replies(json!([
        reply(&golf, &s.john, true),
        reply(&dinner, &s.priya, true)
    ]));
    w.put(&s.party, body).await;
    assert_eq!(w.reply_count().await, 2);

    let path = format!("/events/{golf}");
    w.member(Method::DELETE, &path, None, StatusCode::NO_CONTENT)
        .await;
    assert_eq!(w.reply_count().await, 1);
    let path = format!("/parties/{}", s.party);
    w.member(Method::DELETE, &path, None, StatusCode::NO_CONTENT)
        .await;
    assert_eq!(w.reply_count().await, 0);
}

fn replies_path(event: &str) -> String {
    format!("/events/{event}/replies")
}

#[tokio::test]
async fn a_member_lists_the_replies() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john, &s.priya]).await;
    let dinner = w.event("Dinner", None, &[&s.john]).await;
    let body = replies(json!([
        reply(&golf, &s.john, false),
        reply(&dinner, &s.john, true)
    ]));
    w.put(&s.party, body).await;

    let path = replies_path(&golf);
    let listed = w.member(Method::GET, &path, None, StatusCode::OK).await;

    let updated_at = listed[0]["updated_at"].as_str().expect("a time");
    chrono::DateTime::parse_from_rfc3339(updated_at).expect("RFC 3339");
    assert_eq!(
        listed,
        json!([{ "guest_id": s.john, "attending": false, "updated_at": updated_at,
            "answers": {} }])
    );
}

#[tokio::test]
async fn the_replies_are_in_the_order_of_the_guests() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john, &s.priya, &s.extra]).await;
    let mut guests = [s.john.clone(), s.priya.clone(), s.extra.clone()];
    guests.sort();
    for guest in guests.iter().rev() {
        w.put(&s.party, replies(json!([reply(&golf, guest, true)])))
            .await;
    }

    let path = replies_path(&golf);
    let listed = w.member(Method::GET, &path, None, StatusCode::OK).await;

    let listed = listed.as_array().expect("replies");
    let ids: Vec<&str> = listed
        .iter()
        .map(|item| item["guest_id"].as_str().expect("an ID"))
        .collect();
    assert_eq!(ids, guests);
}

#[tokio::test]
async fn replies_of_a_different_wedding_are_404() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let cookie = w.app.verified_user("eve@example.com").await;
    let tenant = w.app.create_tenant(&cookie, "Eve & Kim").await;

    // The wedding of the event, then the wedding of the other user.
    for (tenant, event) in [
        (w.tenant, golf.as_str()),
        (tenant, golf.as_str()),
        (tenant, "nothing"),
    ] {
        let path = format!("/tenants/{tenant}{}", replies_path(event));
        let response = w.app.request(Method::GET, &path, None, Some(&cookie)).await;
        assert_error(&response, StatusCode::NOT_FOUND, "not_found");
    }
}

#[tokio::test]
async fn replies_need_a_session() {
    let w = wedding().await;
    let golf = w.event("Golf", None, &[]).await;

    let path = format!("/tenants/{}{}", w.tenant, replies_path(&golf));
    let response = w.app.request(Method::GET, &path, None, None).await;

    assert_error(&response, StatusCode::UNAUTHORIZED, "unauthenticated");
}

#[tokio::test]
async fn the_party_gets_the_questions_of_its_events() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let saved = w
        .questions(
            &golf,
            json!([
                choice("Meal", true, &["Beef", "Fish"]),
                written("Song", false)
            ]),
        )
        .await;

    let response = w.get(&s.party).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body["events"][0]["questions"], saved);
    assert_eq!(answers(&response, &golf, &s.john), json!({}));
}

#[tokio::test]
async fn answers_are_saved_and_replaced() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john, &s.priya]).await;
    let q = w
        .questions(
            &golf,
            json!([written("Song", false), written("Allergies", false)]),
        )
        .await;
    let (song, food) = (id(&q[0]), id(&q[1]));

    let body = replies(json!([
        coming(&golf, &s.john, &[(&song, " Jolene "), (&food, "Nuts")]),
        coming(&golf, &s.priya, &[(&song, "Africa")]),
    ]));
    let saved = w.put(&s.party, body).await;

    assert_eq!(
        answers(&saved, &golf, &s.john),
        json!({ &song: "Jolene", &food: "Nuts" })
    );

    let body = replies(json!([coming(&golf, &s.john, &[(&food, "Fish")])]));
    w.put(&s.party, body).await;

    let after = w.get(&s.party).await;
    assert_eq!(answers(&after, &golf, &s.john), json!({ &food: "Fish" }));
    // A pair that is not in the body keeps its answers.
    assert_eq!(answers(&after, &golf, &s.priya), json!({ &song: "Africa" }));
}

#[tokio::test]
async fn a_blank_answer_is_no_answer() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let q = w
        .questions(
            &golf,
            json!([
                written("Song", false),
                choice("Meal", false, &["Beef", "Fish"])
            ]),
        )
        .await;

    let body = replies(json!([coming(
        &golf,
        &s.john,
        &[(&id(&q[0]), "  "), (&id(&q[1]), "")]
    )]));
    let saved = w.put(&s.party, body).await;

    assert_eq!(answers(&saved, &golf, &s.john), json!({}));
    assert_eq!(w.count("rsvp_answers").await, 0);
}

#[tokio::test]
async fn a_save_gives_each_problem() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john, &s.priya]).await;
    let q = w
        .questions(
            &golf,
            json!([written("Song", true), written("Allergies", false)]),
        )
        .await;
    let (song, food) = (id(&q[0]), id(&q[1]));

    // The limit counts characters, not bytes.
    let long = "é".repeat(501);
    let body = replies(json!([
        coming(&golf, &s.priya, &[(&food, &long), (&song, &long)]),
        coming(&golf, &s.john, &[(&song, " ")]),
    ]));
    let response = w.put(&s.party, body).await;

    // The order of the body, then the order of the questions.
    assert_problems(
        &response,
        json!([
            problem(&golf, &s.priya, &song, "too_long"),
            problem(&golf, &s.priya, &food, "too_long"),
            problem(&golf, &s.john, &song, "required"),
        ]),
    );
    assert_eq!(w.reply_count().await, 0);

    let longest = "é".repeat(500);
    let body = replies(json!([coming(&golf, &s.priya, &[(&song, &longest)])]));
    let saved = w.put(&s.party, body).await;
    assert_eq!(answers(&saved, &golf, &s.priya), json!({ &song: longest }));
}

#[tokio::test]
async fn an_unknown_option_is_a_problem() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let q = w
        .questions(
            &golf,
            json!([
                choice("Meal", true, &["Beef", "Fish"]),
                choice("Wine", false, &["Red", "White"])
            ]),
        )
        .await;
    let meal = id(&q[0]);
    let other_option = id(&q[1]["options"][0]);
    let unknown = Uuid::now_v7().to_string();

    for value in ["Beef", &unknown, &other_option] {
        let body = replies(json!([coming(&golf, &s.john, &[(&meal, value)])]));
        let response = w.put(&s.party, body).await;

        assert_problems(
            &response,
            json!([problem(&golf, &s.john, &meal, "unknown_option")]),
        );
    }
    assert_eq!(w.reply_count().await, 0);
}

#[tokio::test]
async fn an_option_in_a_different_form_is_saved_in_the_stored_form() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let q = w
        .questions(
            &golf,
            json!([choice("Meal", false, &["Beef", "Fish", "Veg"])]),
        )
        .await;
    let meal = id(&q[0]);
    let beef = id(&q[0]["options"][0]);

    let upper = format!(" {} ", beef.to_uppercase());
    let body = replies(json!([coming(&golf, &s.john, &[(&meal, &upper)])]));
    let saved = w.put(&s.party, body).await;
    assert_eq!(answers(&saved, &golf, &s.john), json!({ &meal: beef }));

    let mut changed = q[0].clone();
    changed["options"] = json!([q[0]["options"][1], q[0]["options"][2]]);
    w.questions(&golf, json!([changed])).await;

    assert_eq!(w.count("rsvp_answers").await, 0);
}

#[tokio::test]
async fn not_coming_needs_no_answers() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let q = w.questions(&golf, json!([written("Song", true)])).await;
    let song = id(&q[0]);
    let body = replies(json!([coming(&golf, &s.john, &[(&song, "Jolene")])]));
    let saved = w.put(&s.party, body).await;
    assert_eq!(saved.status, StatusCode::OK, "{:?}", saved.body);

    // No answer, then answers that are bad for a guest who comes.
    let long = "a".repeat(501);
    let unknown = Uuid::now_v7().to_string();
    for sent in [
        json!({}),
        json!({ &song: long }),
        json!({ &song: "a\0b" }),
        json!({ &unknown: "Jolene" }),
    ] {
        let mut body = reply(&golf, &s.john, false);
        body["answers"] = sent;
        let saved = w.put(&s.party, replies(json!([body]))).await;

        assert_eq!(attending(&saved, &golf, &s.john), false);
        assert_eq!(answers(&saved, &golf, &s.john), json!({}));
        assert_eq!(w.count("rsvp_answers").await, 0);
    }
}

#[tokio::test]
async fn an_answer_to_an_unknown_question_is_409() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john, &s.priya]).await;
    let dinner = w.event("Dinner", None, &[&s.john]).await;
    w.questions(&golf, json!([written("Song", true)])).await;
    let q = w.questions(&dinner, json!([written("Meal", false)])).await;
    let other = id(&q[0]);
    let unknown = Uuid::now_v7().to_string();

    for question in [&unknown, &other] {
        // The `409` comes before the problem of the first reply.
        let body = replies(json!([
            coming(&golf, &s.priya, &[]),
            coming(&golf, &s.john, &[(question, "Jolene")]),
        ]));
        assert_changed(&w.put(&s.party, body).await);
    }
    assert_eq!(w.reply_count().await, 0);
}

#[tokio::test]
async fn answers_must_be_in_each_reply_and_have_no_nul() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let q = w.questions(&golf, json!([written("Song", false)])).await;
    let song = id(&q[0]);

    for body in [
        json!({ "event_id": golf, "guest_id": s.john, "attending": true }),
        coming(&golf, &s.john, &[(&song, "a\0b")]),
        coming(&golf, &s.john, &[("nothing", "Jolene")]),
    ] {
        let response = w.put(&s.party, replies(json!([body]))).await;
        assert_error(&response, StatusCode::BAD_REQUEST, "invalid_input");
    }
    assert_eq!(w.reply_count().await, 0);
}

#[tokio::test]
async fn a_new_required_question_keeps_old_replies() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let body = replies(json!([reply(&golf, &s.john, true)]));
    w.put(&s.party, body.clone()).await;

    let q = w.questions(&golf, json!([written("Song", true)])).await;

    assert_eq!(attending(&w.get(&s.party).await, &golf, &s.john), true);
    assert_problems(
        &w.put(&s.party, body).await,
        json!([problem(&golf, &s.john, &id(&q[0]), "required")]),
    );
}

#[tokio::test]
async fn a_deleted_question_deletes_its_answers() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let q = w
        .questions(
            &golf,
            json!([written("Song", false), written("Allergies", false)]),
        )
        .await;
    let (song, food) = (id(&q[0]), id(&q[1]));
    let body = replies(json!([coming(
        &golf,
        &s.john,
        &[(&song, "Jolene"), (&food, "Nuts")]
    )]));
    w.put(&s.party, body).await;

    w.questions(&golf, json!([q[1]])).await;

    let after = w.get(&s.party).await;
    assert_eq!(answers(&after, &golf, &s.john), json!({ &food: "Nuts" }));
    assert_eq!(w.count("rsvp_answers").await, 1);
}

#[tokio::test]
async fn a_deleted_option_deletes_its_answers() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let q = w
        .questions(
            &golf,
            json!([choice("Meal", true, &["Beef", "Fish", "Veg"])]),
        )
        .await;
    let meal = id(&q[0]);
    let beef = id(&q[0]["options"][0]);
    let body = replies(json!([coming(&golf, &s.john, &[(&meal, &beef)])]));
    w.put(&s.party, body).await;

    let mut changed = q[0].clone();
    changed["options"] = json!([q[0]["options"][1], q[0]["options"][2]]);
    w.questions(&golf, json!([changed])).await;

    let after = w.get(&s.party).await;
    assert_eq!(attending(&after, &golf, &s.john), true);
    assert_eq!(answers(&after, &golf, &s.john), json!({}));
}

#[tokio::test]
async fn a_new_option_text_keeps_the_answer() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let q = w
        .questions(&golf, json!([choice("Meal", false, &["Beef", "Fish"])]))
        .await;
    let meal = id(&q[0]);
    let beef = id(&q[0]["options"][0]);
    let body = replies(json!([coming(&golf, &s.john, &[(&meal, &beef)])]));
    w.put(&s.party, body).await;

    let mut changed = q[0].clone();
    changed["options"][0]["label"] = json!("Steak");
    w.questions(&golf, json!([changed])).await;

    let after = w.get(&s.party).await;
    assert_eq!(answers(&after, &golf, &s.john), json!({ &meal: beef }));
}

#[tokio::test]
async fn a_member_sees_the_answers() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john, &s.priya]).await;
    let dinner = w.event("Dinner", None, &[&s.john]).await;
    let q = w.questions(&golf, json!([written("Song", false)])).await;
    let song = id(&q[0]);
    let q = w.questions(&dinner, json!([written("Meal", false)])).await;
    let body = replies(json!([
        coming(&golf, &s.john, &[(&song, "Jolene")]),
        coming(&golf, &s.priya, &[]),
        coming(&dinner, &s.john, &[(&id(&q[0]), "Fish")]),
    ]));
    w.put(&s.party, body).await;

    let path = replies_path(&golf);
    let listed = w.member(Method::GET, &path, None, StatusCode::OK).await;

    let listed = listed.as_array().expect("replies");
    let found: Vec<(&Value, &Value)> = listed
        .iter()
        .map(|item| (&item["guest_id"], &item["answers"]))
        .collect();
    let mut expected = [
        (json!(s.john), json!({ &song: "Jolene" })),
        (json!(s.priya), json!({})),
    ];
    expected.sort_by_key(|(guest, _)| guest.to_string());
    let expected: Vec<(&Value, &Value)> = expected.iter().map(|(g, a)| (g, a)).collect();
    assert_eq!(found, expected);
}

// The next tests hold the locks of a second save in a transaction of their own. The
// wait gives the request time to stop at a lock.
const REACH_THE_LOCK: Duration = Duration::from_millis(500);

/// Run `lock` in a transaction, start a reply, then run `then` in the same transaction.
/// Both saves must succeed. `lock` and `then` get the party ID and the event ID.
async fn reply_during_a_save(
    lock: impl FnOnce(&str, &str) -> String,
    then: impl FnOnce(&str, &str) -> String,
) {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let txn = w.app.db.begin().await.expect("begin");
    txn.execute_unprepared(&lock(&s.party, &golf))
        .await
        .expect("lock");
    let statement = then(&s.party, &golf);
    let body = replies(json!([reply(&golf, &s.john, true)]));

    let (response, ()) = tokio::join!(w.put(&s.party, body), async {
        tokio::time::sleep(REACH_THE_LOCK).await;
        let result: Result<_, DbErr> = txn.execute_unprepared(&statement).await;
        result.expect("the other save continues");
        txn.commit().await.expect("commit");
    });

    assert_eq!(attending(&response, &golf, &s.john), true);
}

#[tokio::test]
async fn a_reply_and_a_party_save_do_not_deadlock() {
    // A party save locks the party, then each event of a new plus one.
    reply_during_a_save(
        |party, _| format!("SELECT 1 FROM parties WHERE id = '{party}' FOR UPDATE"),
        |_, event| format!("SELECT 1 FROM wedding_events WHERE id = '{event}' FOR KEY SHARE"),
    )
    .await;
}

#[tokio::test]
async fn a_reply_and_an_invite_save_do_not_deadlock() {
    // An invite save locks the event, then the party.
    reply_during_a_save(
        |_, event| format!("SELECT 1 FROM wedding_events WHERE id = '{event}' FOR NO KEY UPDATE"),
        |party, _| format!("SELECT 1 FROM parties WHERE id = '{party}' FOR SHARE"),
    )
    .await;
}

#[tokio::test]
async fn a_question_save_waits_for_a_reply_save() {
    let w = wedding().await;
    let s = w.smiths().await;
    let golf = w.event("Golf", None, &[&s.john]).await;
    let q = w
        .questions(
            &golf,
            json!([choice("Meal", true, &["Beef", "Fish", "Veg"])]),
        )
        .await;
    let body = replies(json!([coming(
        &golf,
        &s.john,
        &[(&id(&q[0]), &id(&q[0]["options"][0]))]
    )]));
    let mut changed = q[0].clone();
    changed["options"] = json!([q[0]["options"][1], q[0]["options"][2]]);
    // The lock on the party stops the reply after it locks the event and before it
    // writes the answer.
    let txn = w.app.db.begin().await.expect("begin");
    let lock = format!("SELECT 1 FROM parties WHERE id = '{}' FOR UPDATE", s.party);
    txn.execute_unprepared(&lock).await.expect("lock");
    let saved = AtomicBool::new(false);

    let (response, _, ()) = tokio::join!(
        w.put(&s.party, body),
        async {
            tokio::time::sleep(REACH_THE_LOCK).await;
            w.questions(&golf, json!([changed])).await;
            saved.store(true, Ordering::SeqCst);
        },
        async {
            tokio::time::sleep(REACH_THE_LOCK * 2).await;
            assert!(!saved.load(Ordering::SeqCst), "the question save waits");
            txn.commit().await.expect("commit");
        }
    );

    // The reply goes first. Then the question save deletes its answer.
    assert_eq!(attending(&response, &golf, &s.john), true);
    assert_eq!(w.reply_count().await, 1);
    assert_eq!(w.count("rsvp_answers").await, 0);
}
