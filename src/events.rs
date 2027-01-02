//! The events of a wedding. A member calls these routes. The internal port gives a guest
//! only the events of one party. See `rsvps`.

use std::collections::{HashMap, HashSet};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{Datelike, NaiveDate, NaiveTime, Utc};
use chrono_tz::Tz;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, PaginatorTrait,
    QueryFilter, QueryOrder, QuerySelect, Set, Statement, TransactionTrait,
    sea_query::{LockType, OnConflict, Query},
};
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    AppState,
    auth::{extract::TenantMember, validate::validate_text},
    dto::WeddingEvent,
    entities::{event_invites, guests, parties, tenants, wedding_events},
    error::{AppError, AppResult, ErrorBody},
    json::ApiJson,
    questions,
};

const MAX_EVENTS: u64 = 50;
const MAX_NAME_LEN: usize = 100;
const MAX_PLACE_LEN: usize = 200;
const MAX_NOTE_LEN: usize = 1000;
/// Postgres accepts 65,535 values in one statement.
const IDS_PER_STATEMENT: usize = 10_000;
const EVENT_YEARS: std::ops::RangeInclusive<i32> = 2000..=2100;

pub fn tenant_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_events, create_event))
        .routes(routes!(update_event, delete_event))
        .routes(routes!(update_event_invites))
}

// `deserialize_with` makes a missing field an error, so a client cannot remove a value
// by accident.
#[derive(Deserialize, ToSchema)]
struct EventBody {
    name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    date: Option<NaiveDate>,
    /// `HH:MM`, the local time of the place.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    start_time: Option<String>,
    /// The IANA name of the time zone of the place, such as `Europe/London`.
    time_zone: String,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    place: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    note: Option<String>,
}

#[derive(Deserialize, ToSchema)]
struct InvitesBody {
    /// The guests to invite.
    add: Vec<Uuid>,
    /// The guests to remove from the event.
    remove: Vec<Uuid>,
}

/// The checked fields of an event.
struct Details {
    name: String,
    date: Option<NaiveDate>,
    start_time: Option<NaiveTime>,
    time_zone: String,
    place: Option<String>,
    note: Option<String>,
}

/// Check a text. Postgres cannot store the NUL character.
pub(crate) fn check_text(text: &str, max: usize) -> AppResult<String> {
    let text = validate_text(text, max)?;
    if text.contains('\0') {
        return Err(AppError::InvalidInput);
    }
    Ok(text)
}

/// Give `None` for no text and for blank text.
fn optional_text(value: Option<String>, max: usize) -> AppResult<Option<String>> {
    value
        .filter(|text| !text.trim().is_empty())
        .map(|text| check_text(&text, max))
        .transpose()
}

fn check_time(text: &str) -> AppResult<NaiveTime> {
    // The parser also takes `9:00`, so check the length.
    if text.len() != 5 {
        return Err(AppError::InvalidInput);
    }
    NaiveTime::parse_from_str(text, "%H:%M").map_err(|_| AppError::InvalidInput)
}

/// Check the IANA name of a time zone. Keep the text of the client.
fn check_time_zone(text: &str) -> AppResult<String> {
    text.parse::<Tz>().map_err(|_| AppError::InvalidInput)?;
    Ok(text.to_owned())
}

impl EventBody {
    fn check(self) -> AppResult<Details> {
        if self
            .date
            .is_some_and(|date| !EVENT_YEARS.contains(&date.year()))
        {
            return Err(AppError::InvalidInput);
        }
        Ok(Details {
            name: check_text(&self.name, MAX_NAME_LEN)?,
            date: self.date,
            start_time: self.start_time.as_deref().map(check_time).transpose()?,
            time_zone: check_time_zone(&self.time_zone)?,
            place: optional_text(self.place, MAX_PLACE_LEN)?,
            note: optional_text(self.note, MAX_NOTE_LEN)?,
        })
    }
}

/// Find an event of the tenant and lock its row. The lock permits the foreign key check
/// of a new invite, so a party save does not wait for it.
pub(crate) async fn lock_event(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    event_id: &str,
) -> AppResult<wedding_events::Model> {
    let event_id: Uuid = event_id.parse().map_err(|_| AppError::NotFound)?;
    wedding_events::Entity::find_by_id(event_id)
        .filter(wedding_events::Column::TenantId.eq(tenant_id))
        .lock(LockType::NoKeyUpdate)
        .one(db)
        .await?
        .ok_or(AppError::NotFound)
}

/// The invited guests of one event, in the order of the IDs.
pub(crate) async fn guest_ids(db: &impl ConnectionTrait, event_id: Uuid) -> AppResult<Vec<Uuid>> {
    Ok(event_invites::Entity::find()
        .filter(event_invites::Column::EventId.eq(event_id))
        .order_by_asc(event_invites::Column::GuestId)
        .all(db)
        .await?
        .into_iter()
        .map(|invite| invite.guest_id)
        .collect())
}

#[utoipa::path(get, path = "/{tenant_id}/events", operation_id = "listEvents", tag = "events", params(("tenant_id" = Uuid, Path)),
    security(("session" = [])), responses(
    (status = 200, description = "All events of the tenant, by date and time.", body = Vec<WeddingEvent>),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn list_events(
    State(state): State<AppState>,
    member: TenantMember,
) -> AppResult<Json<Vec<WeddingEvent>>> {
    // Read the invites with a join. One statement reads all events.
    let invites = event_invites::Entity::find()
        .inner_join(wedding_events::Entity)
        .filter(wedding_events::Column::TenantId.eq(member.tenant.id))
        .order_by_asc(event_invites::Column::GuestId)
        .all(&state.db)
        .await?;
    let mut by_event: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for invite in invites {
        by_event
            .entry(invite.event_id)
            .or_default()
            .push(invite.guest_id);
    }
    // Postgres puts null last. A UUID v7 grows with time, so the ID decides a tie.
    let events = wedding_events::Entity::find()
        .filter(wedding_events::Column::TenantId.eq(member.tenant.id))
        .order_by_asc(wedding_events::Column::Date)
        .order_by_asc(wedding_events::Column::StartTime)
        .order_by_asc(wedding_events::Column::Id)
        .all(&state.db)
        .await?;
    let event_ids: Vec<Uuid> = events.iter().map(|event| event.id).collect();
    let mut questions = questions::of_events(&state.db, &event_ids).await?;
    Ok(Json(
        events
            .into_iter()
            .map(|event| {
                let ids = by_event.remove(&event.id).unwrap_or_default();
                let questions = questions.remove(&event.id).unwrap_or_default();
                WeddingEvent::new(event, ids, questions)
            })
            .collect(),
    ))
}

#[utoipa::path(post, path = "/{tenant_id}/events", operation_id = "createEvent", tag = "events",
    params(("tenant_id" = Uuid, Path)), request_body = EventBody,
    security(("session" = [])), responses(
    (status = 201, description = "The new event.", body = WeddingEvent),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn create_event(
    State(state): State<AppState>,
    member: TenantMember,
    ApiJson(body): ApiJson<EventBody>,
) -> AppResult<(StatusCode, Json<WeddingEvent>)> {
    let details = body.check()?;
    let txn = state.db.begin().await?;
    // The lock makes two creates count one after the other.
    tenants::Entity::find_by_id(member.tenant.id)
        .lock(LockType::Update)
        .one(&txn)
        .await?
        .ok_or(AppError::NotFound)?;
    let count = wedding_events::Entity::find()
        .filter(wedding_events::Column::TenantId.eq(member.tenant.id))
        .count(&txn)
        .await?;
    if count >= MAX_EVENTS {
        return Err(AppError::InvalidInput);
    }
    let now = Utc::now().fixed_offset();
    let row = wedding_events::Model {
        id: Uuid::now_v7(),
        tenant_id: member.tenant.id,
        name: details.name,
        date: details.date,
        start_time: details.start_time,
        time_zone: details.time_zone,
        place: details.place,
        note: details.note,
        created_at: now,
        updated_at: now,
    };
    row.clone().into_active_model().insert(&txn).await?;
    txn.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(WeddingEvent::new(row, Vec::new(), Vec::new())),
    ))
}

#[utoipa::path(put, path = "/{tenant_id}/events/{event_id}", operation_id = "updateEvent", tag = "events",
    params(("tenant_id" = Uuid, Path), ("event_id" = Uuid, Path)), request_body = EventBody,
    security(("session" = [])), responses(
    (status = 200, description = "The saved event.", body = WeddingEvent),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn update_event(
    State(state): State<AppState>,
    member: TenantMember,
    Path((_, event_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<EventBody>,
) -> AppResult<Json<WeddingEvent>> {
    let details = body.check()?;
    let txn = state.db.begin().await?;
    let mut event = lock_event(&txn, member.tenant.id, &event_id)
        .await?
        .into_active_model();
    event.name = Set(details.name);
    event.date = Set(details.date);
    event.start_time = Set(details.start_time);
    event.time_zone = Set(details.time_zone);
    event.place = Set(details.place);
    event.note = Set(details.note);
    event.updated_at = Set(Utc::now().fixed_offset());
    let event = event.update(&txn).await?;
    let ids = guest_ids(&txn, event.id).await?;
    let questions = questions::of_event(&txn, event.id).await?;
    txn.commit().await?;
    Ok(Json(WeddingEvent::new(event, ids, questions)))
}

#[utoipa::path(delete, path = "/{tenant_id}/events/{event_id}", operation_id = "deleteEvent", tag = "events",
    params(("tenant_id" = Uuid, Path), ("event_id" = Uuid, Path)),
    security(("session" = [])), responses(
    (status = 204, description = "The event and its invites are gone."),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn delete_event(
    State(state): State<AppState>,
    member: TenantMember,
    Path((_, event_id)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    let event_id: Uuid = event_id.parse().map_err(|_| AppError::NotFound)?;
    let result = wedding_events::Entity::delete_many()
        .filter(wedding_events::Column::Id.eq(event_id))
        .filter(wedding_events::Column::TenantId.eq(member.tenant.id))
        .exec(&state.db)
        .await?;
    if result.rows_affected == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Add and remove invites of one event. The API changes only the IDs in the body, so a
/// save by one member keeps the invites of a different member.
#[utoipa::path(post, path = "/{tenant_id}/events/{event_id}/invites", operation_id = "updateEventInvites", tag = "events",
    params(("tenant_id" = Uuid, Path), ("event_id" = Uuid, Path)), request_body = InvitesBody,
    security(("session" = [])), responses(
    (status = 200, description = "The event with its invites.", body = WeddingEvent),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn update_event_invites(
    State(state): State<AppState>,
    member: TenantMember,
    Path((_, event_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<InvitesBody>,
) -> AppResult<Json<WeddingEvent>> {
    let add: HashSet<Uuid> = body.add.into_iter().collect();
    let remove: HashSet<Uuid> = body.remove.into_iter().collect();
    if !add.is_disjoint(&remove) {
        return Err(AppError::InvalidInput);
    }
    let add: Vec<Uuid> = add.into_iter().collect();
    let remove: Vec<Uuid> = remove.into_iter().collect();

    let txn = state.db.begin().await?;
    let event = lock_event(&txn, member.tenant.id, &event_id).await?;
    for ids in add.chunks(IDS_PER_STATEMENT) {
        // A party save locks the party before its guests. Lock in the same order, or
        // the two saves can stop each other. The lock also stops a delete of a guest
        // before the commit.
        // A subquery, so the lock takes only the party rows.
        let mut of_the_guests = Query::select();
        of_the_guests
            .column(guests::Column::PartyId)
            .from(guests::Entity)
            .and_where(guests::Column::Id.is_in(ids.iter().copied()));
        parties::Entity::find()
            .filter(parties::Column::TenantId.eq(member.tenant.id))
            .filter(parties::Column::Id.in_subquery(of_the_guests))
            .order_by_asc(parties::Column::Id)
            .lock(LockType::Share)
            .all(&txn)
            .await?;
        // Read the guests after the lock, so a party save cannot change them.
        let found = guests::Entity::find()
            .inner_join(parties::Entity)
            .filter(parties::Column::TenantId.eq(member.tenant.id))
            .filter(guests::Column::Id.is_in(ids.iter().copied()))
            .all(&txn)
            .await?
            .len();
        if found != ids.len() {
            return Err(AppError::InvalidInput);
        }
        let rows = ids.iter().map(|guest_id| event_invites::ActiveModel {
            event_id: Set(event.id),
            guest_id: Set(*guest_id),
        });
        event_invites::Entity::insert_many(rows)
            .on_conflict(
                OnConflict::columns([
                    event_invites::Column::EventId,
                    event_invites::Column::GuestId,
                ])
                .do_nothing()
                .to_owned(),
            )
            .exec_without_returning(&txn)
            .await?;
    }
    for ids in remove.chunks(IDS_PER_STATEMENT) {
        event_invites::Entity::delete_many()
            .filter(event_invites::Column::EventId.eq(event.id))
            .filter(event_invites::Column::GuestId.is_in(ids.iter().copied()))
            .exec(&txn)
            .await?;
    }
    let ids = guest_ids(&txn, event.id).await?;
    let questions = questions::of_event(&txn, event.id).await?;
    txn.commit().await?;
    Ok(Json(WeddingEvent::new(event, ids, questions)))
}

/// Give a new plus one each invite of its host. The lock skips an event that a member
/// deletes at the same time.
pub async fn copy_invites(
    db: &impl ConnectionTrait,
    host_id: Uuid,
    plus_one_id: Uuid,
) -> AppResult<()> {
    db.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO event_invites (event_id, guest_id) \
         SELECT e.id, $1 FROM event_invites i \
         JOIN wedding_events e ON e.id = i.event_id \
         WHERE i.guest_id = $2 \
         FOR KEY SHARE OF e",
        [plus_one_id.into(), host_id.into()],
    ))
    .await?;
    Ok(())
}
