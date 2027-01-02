//! The replies to the events. The internal port gives and saves the replies of one
//! party. A member reads the replies of one event.
//!
//! A guest sees only the events of the party, with IDs and names. Do not add contact
//! details, the address or the tags. Do not write a name or a reply to a log. Do not
//! write a question, an option or an answer to a log.

use std::collections::{HashMap, HashSet};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::{NaiveDate, Utc};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Set, TransactionTrait,
    sea_query::{Expr, ExprTrait, IntoCondition, LockType, OnConflict},
};
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    AppState,
    auth::extract::TenantMember,
    dto::{EventQuestion, EventReply},
    entities::{
        event_invites, event_questions::QuestionKind, guests, parties, rsvp_answers, rsvps,
        wedding_events,
    },
    error::{AppError, AppResult, ErrorBody},
    parties::{check_name, optional},
    questions,
};

const MAX_ANSWER_LEN: usize = 500;

/// The answers of some replies, by the event and the guest, then by the question.
type Answers = HashMap<(Uuid, Uuid), HashMap<Uuid, String>>;

pub fn tenant_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list_replies))
}

/// The events of one party, with the reply of each invited guest.
#[derive(Serialize)]
pub struct PartyRsvp {
    party_id: Uuid,
    /// The guests of the party that are not a plus one.
    names: Vec<String>,
    events: Vec<RsvpEvent>,
}

#[derive(Serialize)]
struct RsvpEvent {
    id: Uuid,
    name: String,
    date: Option<NaiveDate>,
    /// `HH:MM`, the local time of the place.
    start_time: Option<String>,
    time_zone: String,
    place: Option<String>,
    note: Option<String>,
    /// The questions to each guest who comes, in order.
    questions: Vec<EventQuestion>,
    /// The guests of the party that have an invite to this event.
    people: Vec<Person>,
}

#[derive(Serialize)]
struct Person {
    guest_id: Uuid,
    /// `null` for a plus one whose name is not known.
    name: Option<String>,
    /// The name of the host. `null` for a guest that is not a plus one.
    plus_one_of: Option<String>,
    /// `null` without a reply.
    attending: Option<bool>,
    /// The answers, by the ID of the question.
    answers: HashMap<Uuid, String>,
}

#[derive(Deserialize)]
pub struct SaveRsvpBody {
    replies: Vec<Reply>,
    plus_one_names: Vec<PlusOneName>,
}

#[derive(Deserialize)]
struct Reply {
    event_id: Uuid,
    guest_id: Uuid,
    attending: bool,
    /// The answers, by the ID of the question. Without effect if `attending` is false.
    answers: HashMap<Uuid, String>,
}

#[derive(Deserialize)]
struct PlusOneName {
    guest_id: Uuid,
    /// A blank name removes the name.
    name: String,
}

/// Why the API does not save the replies.
#[derive(Debug)]
pub enum SaveError {
    App(AppError),
    /// The answers that are not good, in the order of the body, then of the questions.
    Problems(Vec<Problem>),
}

/// One answer that is not good. It does not hold the text of the answer.
#[derive(Debug, Serialize)]
pub struct Problem {
    event_id: Uuid,
    guest_id: Uuid,
    question_id: Uuid,
    code: ProblemCode,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum ProblemCode {
    Required,
    TooLong,
    UnknownOption,
}

impl IntoResponse for SaveError {
    fn into_response(self) -> Response {
        /// Only the internal port gives this body, so its code is not an `ErrorCode`.
        #[derive(Serialize)]
        struct InvalidReply {
            error: &'static str,
            problems: Vec<Problem>,
        }

        match self {
            Self::App(error) => error.into_response(),
            Self::Problems(problems) => {
                let body = InvalidReply {
                    error: "invalid_reply",
                    problems,
                };
                (StatusCode::BAD_REQUEST, Json(body)).into_response()
            }
        }
    }
}

impl From<AppError> for SaveError {
    fn from(error: AppError) -> Self {
        Self::App(error)
    }
}

impl From<sea_orm::DbErr> for SaveError {
    fn from(error: sea_orm::DbErr) -> Self {
        Self::App(error.into())
    }
}

/// The guests of one party, in the order of the party.
async fn party_guests(db: &impl ConnectionTrait, party_id: Uuid) -> AppResult<Vec<guests::Model>> {
    Ok(guests::Entity::find()
        .filter(guests::Column::PartyId.eq(party_id))
        .order_by_asc(guests::Column::Position)
        .all(db)
        .await?)
}

/// The invites of some guests, as pairs of an event and a guest.
async fn invite_pairs(
    db: &impl ConnectionTrait,
    guest_ids: impl IntoIterator<Item = Uuid>,
) -> AppResult<HashSet<(Uuid, Uuid)>> {
    Ok(event_invites::Entity::find()
        .filter(event_invites::Column::GuestId.is_in(guest_ids))
        .all(db)
        .await?
        .into_iter()
        .map(|invite| (invite.event_id, invite.guest_id))
        .collect())
}

/// The answers that match `filter`, with one query.
async fn answers_where(
    db: &impl ConnectionTrait,
    filter: impl IntoCondition,
) -> AppResult<Answers> {
    let mut answers = Answers::new();
    for row in rsvp_answers::Entity::find().filter(filter).all(db).await? {
        answers
            .entry((row.event_id, row.guest_id))
            .or_default()
            .insert(row.question_id, row.value);
    }
    Ok(answers)
}

/// Check one answer that is not blank. Give the text to store.
fn check_answer(question: &EventQuestion, value: &str) -> Result<String, ProblemCode> {
    match question.kind {
        QuestionKind::Text if value.chars().count() > MAX_ANSWER_LEN => Err(ProblemCode::TooLong),
        QuestionKind::Text => Ok(value.to_owned()),
        // The question save deletes answers by the exact text of the ID of the option.
        // Thus store that text, also if the body has a different form of the UUID.
        QuestionKind::Choice => value
            .parse::<Uuid>()
            .ok()
            .filter(|id| question.options.iter().any(|option| option.id == *id))
            .map(|id| id.to_string())
            .ok_or(ProblemCode::UnknownOption),
    }
}

/// Check the answers of each guest who comes, and give the rows to save. A question that
/// is not there now stops the check before the problems.
fn check_answers(
    replies: &[Reply],
    questions: &HashMap<Uuid, Vec<EventQuestion>>,
) -> Result<Vec<rsvp_answers::ActiveModel>, SaveError> {
    let mut rows = Vec::new();
    let mut problems = Vec::new();
    for reply in replies.iter().filter(|reply| reply.attending) {
        let of_event = questions
            .get(&reply.event_id)
            .map_or(&[][..], Vec::as_slice);
        if !reply
            .answers
            .keys()
            .all(|id| of_event.iter().any(|question| question.id == *id))
        {
            return Err(AppError::RsvpChanged.into());
        }
        for question in of_event {
            let value = reply
                .answers
                .get(&question.id)
                .map(|value| value.trim())
                .filter(|value| !value.is_empty());
            let checked = match value {
                Some(value) => check_answer(question, value).map(Some),
                None if question.required => Err(ProblemCode::Required),
                None => Ok(None),
            };
            match checked {
                Ok(Some(value)) => rows.push(rsvp_answers::ActiveModel {
                    event_id: Set(reply.event_id),
                    guest_id: Set(reply.guest_id),
                    question_id: Set(question.id),
                    value: Set(value),
                }),
                Ok(None) => {}
                Err(code) => problems.push(Problem {
                    event_id: reply.event_id,
                    guest_id: reply.guest_id,
                    question_id: question.id,
                    code,
                }),
            }
        }
    }
    if problems.is_empty() {
        Ok(rows)
    } else {
        Err(SaveError::Problems(problems))
    }
}

/// The events of a party and the replies to them.
pub async fn load(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    party_id: Uuid,
) -> AppResult<PartyRsvp> {
    parties::Entity::find_by_id(party_id)
        .filter(parties::Column::TenantId.eq(tenant_id))
        .one(db)
        .await?
        .ok_or(AppError::NotFound)?;
    let members = party_guests(db, party_id).await?;
    let ids: Vec<Uuid> = members.iter().map(|guest| guest.id).collect();
    let invites = invite_pairs(db, ids.iter().copied()).await?;
    let mut answers = answers_where(db, rsvp_answers::Column::GuestId.is_in(ids.clone())).await?;
    let replies: HashMap<(Uuid, Uuid), bool> = rsvps::Entity::find()
        .filter(rsvps::Column::GuestId.is_in(ids))
        .all(db)
        .await?
        .into_iter()
        .map(|reply| ((reply.event_id, reply.guest_id), reply.attending))
        .collect();
    let invited: HashSet<Uuid> = invites.iter().map(|(event_id, _)| *event_id).collect();
    // The order of the events is that of the list of a member.
    let events = wedding_events::Entity::find()
        .filter(wedding_events::Column::TenantId.eq(tenant_id))
        .filter(wedding_events::Column::Id.is_in(invited))
        .order_by_asc(wedding_events::Column::Date)
        .order_by_asc(wedding_events::Column::StartTime)
        .order_by_asc(wedding_events::Column::Id)
        .all(db)
        .await?;
    let event_ids: Vec<Uuid> = events.iter().map(|event| event.id).collect();
    let mut questions = questions::of_events(db, &event_ids).await?;

    let host_names: HashMap<Uuid, &str> = members
        .iter()
        .filter_map(|guest| Some((guest.id, guest.name.as_deref()?)))
        .collect();
    let events = events
        .into_iter()
        .map(|event| {
            let people = members
                .iter()
                .filter(|guest| invites.contains(&(event.id, guest.id)))
                .map(|guest| Person {
                    guest_id: guest.id,
                    name: guest.name.clone(),
                    plus_one_of: guest
                        .plus_one_of_guest_id
                        .and_then(|host| host_names.get(&host))
                        .map(|name| (*name).to_owned()),
                    attending: replies.get(&(event.id, guest.id)).copied(),
                    answers: answers.remove(&(event.id, guest.id)).unwrap_or_default(),
                })
                .collect();
            RsvpEvent {
                id: event.id,
                name: event.name,
                date: event.date,
                start_time: event
                    .start_time
                    .map(|time| time.format("%H:%M").to_string()),
                time_zone: event.time_zone,
                place: event.place,
                note: event.note,
                questions: questions.remove(&event.id).unwrap_or_default(),
                people,
            }
        })
        .collect();
    Ok(PartyRsvp {
        party_id,
        names: members
            .iter()
            .filter(|guest| guest.plus_one_of_guest_id.is_none())
            .filter_map(|guest| guest.name.clone())
            .collect(),
        events,
    })
}

/// Save the replies, the answers and the names of the plus ones of one party. The API
/// saves all of them or none of them. A reply that is not in the body stays, with its
/// answers.
pub async fn save(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    party_id: Uuid,
    body: SaveRsvpBody,
) -> Result<PartyRsvp, SaveError> {
    let mut pairs = HashSet::new();
    if !body
        .replies
        .iter()
        .all(|reply| pairs.insert((reply.event_id, reply.guest_id)))
    {
        return Err(AppError::InvalidInput.into());
    }
    // Postgres cannot store the NUL character in a text column.
    let mut sent = body
        .replies
        .iter()
        .filter(|reply| reply.attending)
        .flat_map(|reply| reply.answers.values());
    if sent.any(|value| value.contains('\0')) {
        return Err(AppError::InvalidInput.into());
    }
    let mut named = HashSet::new();
    let mut plus_one_names = Vec::new();
    for entry in body.plus_one_names {
        if !named.insert(entry.guest_id) {
            return Err(AppError::InvalidInput.into());
        }
        plus_one_names.push((entry.guest_id, optional(Some(entry.name), check_name)?));
    }

    let txn = db.begin().await?;
    // Lock the events before the party. The event invites save also locks an event
    // before a party, and a different order can deadlock.
    let event_ids: HashSet<Uuid> = body.replies.iter().map(|reply| reply.event_id).collect();
    let events = wedding_events::Entity::find()
        .filter(wedding_events::Column::TenantId.eq(tenant_id))
        .filter(wedding_events::Column::Id.is_in(event_ids.iter().copied()))
        .order_by_asc(wedding_events::Column::Id)
        .lock(LockType::Share)
        .all(&txn)
        .await?;
    if events.len() != event_ids.len() {
        return Err(AppError::RsvpChanged.into());
    }
    // The lock stops a change of the guests before the commit.
    parties::Entity::find_by_id(party_id)
        .filter(parties::Column::TenantId.eq(tenant_id))
        .lock(LockType::Update)
        .one(&txn)
        .await?
        .ok_or(AppError::NotFound)?;

    let members = party_guests(&txn, party_id).await?;
    let invites = invite_pairs(&txn, members.iter().map(|guest| guest.id)).await?;
    let plus_ones: HashSet<Uuid> = members
        .iter()
        .filter(|guest| guest.plus_one_of_guest_id.is_some())
        .map(|guest| guest.id)
        .collect();
    if !pairs.is_subset(&invites) || !named.is_subset(&plus_ones) {
        return Err(AppError::RsvpChanged.into());
    }
    // The lock on the events stops a change of the questions before the commit.
    let event_ids: Vec<Uuid> = event_ids.into_iter().collect();
    let questions = questions::of_events(&txn, &event_ids).await?;
    let answers = check_answers(&body.replies, &questions)?;

    // Each reply has an invite, so one statement holds them all.
    if !body.replies.is_empty() {
        let now = Utc::now().fixed_offset();
        let rows = body.replies.iter().map(|reply| rsvps::ActiveModel {
            event_id: Set(reply.event_id),
            guest_id: Set(reply.guest_id),
            attending: Set(reply.attending),
            updated_at: Set(now),
        });
        rsvps::Entity::insert_many(rows)
            .on_conflict(
                OnConflict::columns([rsvps::Column::EventId, rsvps::Column::GuestId])
                    .update_columns([rsvps::Column::Attending, rsvps::Column::UpdatedAt])
                    .to_owned(),
            )
            .exec_without_returning(&txn)
            .await?;
        // Delete the old answers of each pair. The new ones follow.
        rsvp_answers::Entity::delete_many()
            .filter(
                Expr::tuple([
                    Expr::col(rsvp_answers::Column::EventId),
                    Expr::col(rsvp_answers::Column::GuestId),
                ])
                .in_tuples(pairs),
            )
            .exec(&txn)
            .await?;
    }
    if !answers.is_empty() {
        rsvp_answers::Entity::insert_many(answers)
            .exec_without_returning(&txn)
            .await?;
    }
    for (guest_id, name) in plus_one_names {
        guests::Entity::update_many()
            .col_expr(guests::Column::Name, Expr::value(name))
            .filter(guests::Column::Id.eq(guest_id))
            .exec(&txn)
            .await?;
    }
    let saved = load(&txn, tenant_id, party_id).await?;
    txn.commit().await?;
    Ok(saved)
}

#[utoipa::path(get, path = "/{tenant_id}/events/{event_id}/replies", operation_id = "listReplies", tag = "events",
    params(("tenant_id" = Uuid, Path), ("event_id" = Uuid, Path)),
    security(("session" = [])), responses(
    (status = 200, description = "The replies to the event, in the order of the guest IDs. A guest without a reply is not in the list.", body = Vec<EventReply>),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn list_replies(
    State(state): State<AppState>,
    member: TenantMember,
    Path((_, event_id)): Path<(String, String)>,
) -> AppResult<Json<Vec<EventReply>>> {
    let event_id: Uuid = event_id.parse().map_err(|_| AppError::NotFound)?;
    wedding_events::Entity::find_by_id(event_id)
        .filter(wedding_events::Column::TenantId.eq(member.tenant.id))
        .one(&state.db)
        .await?
        .ok_or(AppError::NotFound)?;
    let replies = rsvps::Entity::find()
        .filter(rsvps::Column::EventId.eq(event_id))
        .order_by_asc(rsvps::Column::GuestId)
        .all(&state.db)
        .await?;
    let mut answers = answers_where(&state.db, rsvp_answers::Column::EventId.eq(event_id)).await?;
    let replies = replies.into_iter().map(|reply| {
        let answers = answers.remove(&(event_id, reply.guest_id));
        EventReply::new(reply, answers.unwrap_or_default())
    });
    Ok(Json(replies.collect()))
}
