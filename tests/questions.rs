//! The questions of an event. A member saves all of them in one request.
mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use serde_json::{Value, json};
use uuid::Uuid;

/// A verified user and a wedding with one event.
struct Wedding {
    app: TestApp,
    cookie: String,
    tenant: Uuid,
    event: String,
}

async fn wedding() -> Wedding {
    let app = TestApp::spawn().await;
    let cookie = app.verified_user("alex@example.com").await;
    let tenant = app.create_tenant(&cookie, "Alex & Sam").await;
    let mut w = Wedding {
        app,
        cookie,
        tenant,
        event: String::new(),
    };
    w.event = w.add_event("Dinner").await;
    w
}

fn details(name: &str) -> Value {
    json!({ "name": name, "date": null, "start_time": null, "time_zone": "Europe/London",
        "place": null, "note": null })
}

impl Wedding {
    async fn send(&self, method: Method, path: &str, body: Option<Value>) -> TestResponse {
        let path = format!("/tenants/{}{path}", self.tenant);
        self.app
            .request(method, &path, body, Some(&self.cookie))
            .await
    }

    async fn add_event(&self, name: &str) -> String {
        let response = self
            .send(Method::POST, "/events", Some(details(name)))
            .await;
        assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
        text(&response.body["id"])
    }

    async fn save(&self, event: &str, questions: Value) -> TestResponse {
        let path = format!("/events/{event}/questions");
        let body = json!({ "questions": questions });
        self.send(Method::PUT, &path, Some(body)).await
    }

    /// Save the questions of the event and give them as the API returns them.
    async fn saved(&self, questions: Value) -> Value {
        let response = self.save(&self.event, questions).await;
        assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
        response.body["questions"].clone()
    }

    /// The questions of the event in the list of events.
    async fn listed(&self) -> Value {
        let response = self.send(Method::GET, "/events", None).await;
        assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
        let events = response.body.as_array().expect("a list of events");
        let event = events
            .iter()
            .find(|event| event["id"] == self.event.as_str())
            .expect("the event");
        event["questions"].clone()
    }
}

fn text(value: &Value) -> String {
    value.as_str().expect("a string").to_owned()
}

fn written(label: &str) -> Value {
    json!({ "id": null, "kind": "text", "label": label, "required": false, "options": [] })
}

fn choice(label: &str, options: &[&str]) -> Value {
    let options: Vec<Value> = options
        .iter()
        .map(|label| json!({ "id": null, "label": label }))
        .collect();
    json!({ "id": null, "kind": "choice", "label": label, "required": true, "options": options })
}

/// A valid question with one field changed.
fn with(mut question: Value, field: &str, value: Value) -> Value {
    question[field] = value;
    question
}

#[tokio::test]
async fn questions_keep_their_order_and_ids() {
    let w = wedding().await;
    let first = w
        .saved(json!([
            choice(" Meal ", &[" Beef ", "Fish"]),
            written("Allergies")
        ]))
        .await;
    let meal = &first[0];
    let allergies = &first[1];
    assert_eq!(
        *meal,
        json!({ "id": meal["id"], "kind": "choice", "label": "Meal", "required": true,
            "options": [
                { "id": meal["options"][0]["id"], "label": "Beef" },
                { "id": meal["options"][1]["id"], "label": "Fish" },
            ] })
    );
    for id in [&meal["id"], &meal["options"][0]["id"], &allergies["id"]] {
        let id: Uuid = text(id).parse().expect("a UUID");
        assert_eq!(id.get_version_num(), 7);
    }

    let mut changed = meal.clone();
    changed["label"] = json!("Main course");
    changed["required"] = json!(false);
    changed["options"] = json!([
        { "id": meal["options"][1]["id"], "label": "Sea bass" },
        { "id": meal["options"][0]["id"], "label": "Beef" },
        { "id": null, "label": "Vegan" },
    ]);
    let second = w.saved(json!([allergies, changed])).await;

    changed["options"][2]["id"] = second[1]["options"][2]["id"].clone();
    assert!(changed["options"][2]["id"].is_string());
    assert_eq!(second, json!([allergies, changed]));
    assert_eq!(w.listed().await, second);
}

#[tokio::test]
async fn a_new_event_has_no_questions() {
    let w = wedding().await;
    let response = w.send(Method::POST, "/events", Some(details("Golf"))).await;
    assert_eq!(response.status, StatusCode::CREATED, "{:?}", response.body);
    assert_eq!(response.body["questions"], json!([]));
    assert_eq!(w.listed().await, json!([]));
}

#[tokio::test]
async fn a_question_that_is_not_in_the_body_goes() {
    let w = wedding().await;
    let two = w
        .saved(json!([written("Song"), written("Allergies")]))
        .await;

    let one = w.saved(json!([two[1]])).await;

    assert_eq!(one, json!([two[1]]));
    assert_eq!(w.listed().await, one);
    assert_eq!(w.saved(json!([])).await, json!([]));
    assert_eq!(w.listed().await, json!([]));
}

#[tokio::test]
async fn the_type_of_a_question_cannot_change() {
    let w = wedding().await;
    let before = w.saved(json!([written("Song")])).await;
    let mut body = choice("Song", &["Yes", "No"]);
    body["id"] = before[0]["id"].clone();

    let response = w.save(&w.event, json!([body])).await;

    assert_eq!(response.status, StatusCode::BAD_REQUEST);
    assert_eq!(response.body, json!({ "error": "invalid_input" }));
    assert_eq!(w.listed().await, before);
}

#[tokio::test]
async fn questions_reject_bad_input() {
    let w = wedding().await;
    // The limits count characters, not bytes.
    let long_option = "é".repeat(100);
    let options: Vec<String> = (0..19).map(|n| n.to_string()).collect();
    let mut options: Vec<&str> = options.iter().map(String::as_str).collect();
    options.push(&long_option);
    let mut at_the_limits = vec![written(&"é".repeat(200)); 19];
    at_the_limits.push(choice("Meal", &options));
    let before = w.saved(json!(at_the_limits)).await;
    let before = w
        .saved(json!([before[19], choice("Wine", &["Red", "White"])]))
        .await;

    let other_event = w.add_event("Golf").await;
    let response = w.save(&other_event, json!([written("Clubs")])).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let other_question = response.body["questions"][0].clone();

    let meal = before[0].clone();
    let wine = before[1].clone();
    let many_options: Vec<String> = (0..21).map(|n| n.to_string()).collect();
    let many_options: Vec<&str> = many_options.iter().map(String::as_str).collect();
    let option = |id: &Value, label: &str| json!({ "id": id, "label": label });
    let new = json!(null);
    let cases = [
        ("blank label", json!([written("  ")])),
        ("long label", json!([written(&"a".repeat(201))])),
        ("NUL in a label", json!([written("a\0b")])),
        ("21 questions", json!(vec![written("Song"); 21])),
        ("1 option", json!([choice("Meal", &["Beef"])])),
        ("21 options", json!([choice("Meal", &many_options)])),
        ("blank option", json!([choice("Meal", &["Beef", " "])])),
        (
            "long option",
            json!([choice("Meal", &["Beef", &"a".repeat(101)])]),
        ),
        ("NUL in an option", json!([choice("Meal", &["Beef", "\0"])])),
        (
            "text with an option",
            json!([with(
                written("Song"),
                "options",
                json!([option(&new, "Beef")])
            )]),
        ),
        ("same options", json!([choice("Meal", &["Beef", " beef "])])),
        ("ID of a different event", json!([other_question.clone()])),
        (
            "unknown ID",
            json!([with(written("Song"), "id", json!(Uuid::now_v7()))]),
        ),
        ("an ID two times", json!([meal, meal])),
        (
            "option ID of a different question",
            json!([
                with(
                    meal.clone(),
                    "options",
                    json!([wine["options"][0], option(&new, "Fish")])
                ),
                wine
            ]),
        ),
        (
            "option ID in a new question",
            json!([with(
                choice("Meal", &["Beef", "Fish"]),
                "options",
                json!([meal["options"][0], option(&new, "Fish")])
            )]),
        ),
        (
            "an option ID two times",
            json!([with(
                meal.clone(),
                "options",
                json!([
                    meal["options"][0],
                    option(&meal["options"][0]["id"], "Fish")
                ])
            )]),
        ),
        (
            "no ID field",
            json!([{ "kind": "text", "label": "Song", "required": false, "options": [] }]),
        ),
        (
            "unknown type",
            json!([with(written("Song"), "kind", json!("date"))]),
        ),
    ];
    for (label, questions) in cases {
        let response = w.save(&w.event, questions).await;
        assert_eq!(response.status, StatusCode::BAD_REQUEST, "{label}");
        assert_eq!(
            response.body,
            json!({ "error": "invalid_input" }),
            "{label}"
        );
    }
    assert_eq!(w.listed().await, before);
}

#[tokio::test]
async fn an_event_save_keeps_the_questions() {
    let w = wedding().await;
    let saved = w
        .saved(json!([written("Song"), choice("Meal", &["Beef", "Fish"])]))
        .await;
    let path = format!("/events/{}", w.event);

    let response = w.send(Method::PUT, &path, Some(details("Supper"))).await;

    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body["questions"], saved);
    let body = json!({ "add": [], "remove": [] });
    let response = w
        .send(Method::POST, &format!("{path}/invites"), Some(body))
        .await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    assert_eq!(response.body["questions"], saved);
    assert_eq!(w.listed().await, saved);
}

#[tokio::test]
async fn questions_of_a_different_wedding_are_404() {
    let w = wedding().await;
    let before = w.saved(json!([written("Song")])).await;
    let cookie = w.app.verified_user("sam@example.com").await;
    let tenant = w.app.create_tenant(&cookie, "Kim & Lee").await;
    let body = json!({ "questions": [] });

    // Its own tenant with our event, our tenant, and an ID that is not a UUID.
    for (tenant, event) in [
        (tenant, w.event.as_str()),
        (w.tenant, w.event.as_str()),
        (tenant, "nope"),
    ] {
        let path = format!("/tenants/{tenant}/events/{event}/questions");
        let response = w
            .app
            .request(Method::PUT, &path, Some(body.clone()), Some(&cookie))
            .await;
        assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(response.body, json!({ "error": "not_found" }));
    }
    assert_eq!(w.listed().await, before);
}
