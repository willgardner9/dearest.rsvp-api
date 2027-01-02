//! The guest list of a tenant: parties and their guests. A member calls these routes.
//!
//! The guest list holds personal data. Do not write it to a log. The internal port gives
//! only the IDs and names of one party to a guest. See `identify`.

use std::collections::HashMap;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, IntoActiveModel, QueryFilter,
    QueryOrder, QuerySelect, Set, TransactionTrait, sea_query::LockType,
};
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    AppState,
    auth::{
        extract::TenantMember,
        token::new_invite_link_token,
        validate::{normalize_email, validate_name, validate_text},
    },
    dto::{Guest, Party},
    entities::{guests, parties},
    error::{AppError, AppResult, ErrorBody},
    events,
    json::ApiJson,
};

const MAX_PARTIES_PER_REQUEST: usize = 500;
const MAX_GUESTS_PER_PARTY: usize = 50;
const MAX_PHONE_LEN: usize = 40;
const MAX_ADDRESS_LEN: usize = 500;
const MAX_PARTY_NAME_LEN: usize = 100;
const MAX_TAG_LEN: usize = 40;
const MAX_TAGS: usize = 10;
/// Postgres accepts 65,535 values in one statement. A guest has 8 values.
const GUESTS_PER_INSERT: usize = 1_000;

pub fn tenant_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_parties, create_parties))
        .routes(routes!(update_party, delete_party))
}

// Serde reads an `Option` field that is not in the body as `None`. `deserialize_with`
// makes a missing field an error, so a client cannot remove a value by accident.
#[derive(Deserialize, ToSchema)]
struct NewPlusOne {
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    name: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    email: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    phone: Option<String>,
    tags: Vec<String>,
}

#[derive(Deserialize, ToSchema)]
struct NewGuest {
    name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    email: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    phone: Option<String>,
    tags: Vec<String>,
    plus_ones: Vec<NewPlusOne>,
}

#[derive(Deserialize, ToSchema)]
struct NewParty {
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    name: Option<String>,
    tags: Vec<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    address: Option<String>,
    guests: Vec<NewGuest>,
}

#[derive(Deserialize, ToSchema)]
struct CreatePartiesBody {
    parties: Vec<NewParty>,
}

#[derive(Deserialize, ToSchema)]
struct PlusOneInput {
    /// The ID of a plus one of this host, or null for a new one.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    id: Option<Uuid>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    name: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    email: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    phone: Option<String>,
    tags: Vec<String>,
}

#[derive(Deserialize, ToSchema)]
struct GuestInput {
    /// The ID of a guest of this party, or null for a new guest.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    id: Option<Uuid>,
    name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    email: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    phone: Option<String>,
    tags: Vec<String>,
    plus_ones: Vec<PlusOneInput>,
}

#[derive(Deserialize, ToSchema)]
struct UpdatePartyBody {
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    name: Option<String>,
    tags: Vec<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    address: Option<String>,
    guests: Vec<GuestInput>,
}

/// The checked fields of one guest. A plus one can have no name.
struct Contact {
    name: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    tags: Vec<String>,
}

/// Give `None` for no text and for blank text. Else check the text with `check`.
pub(crate) fn optional(
    value: Option<String>,
    check: impl FnOnce(&str) -> AppResult<String>,
) -> AppResult<Option<String>> {
    value
        .filter(|text| !text.trim().is_empty())
        .map(|text| check(&text))
        .transpose()
}

/// Postgres cannot store the NUL character in a text column.
fn without_nul(text: String) -> AppResult<String> {
    if text.contains('\0') {
        Err(AppError::InvalidInput)
    } else {
        Ok(text)
    }
}

pub(crate) fn check_name(name: &str) -> AppResult<String> {
    without_nul(validate_name(name)?)
}

/// Give the tags in small letters, without a duplicate.
fn check_tags(tags: Vec<String>) -> AppResult<Vec<String>> {
    let mut checked: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim().to_lowercase();
        let has_mark = tag.contains(|c: char| c.is_whitespace() || c == ',' || c == '#');
        if tag.is_empty() || has_mark || tag.chars().count() > MAX_TAG_LEN {
            return Err(AppError::InvalidInput);
        }
        if !checked.contains(&tag) {
            checked.push(without_nul(tag)?);
        }
        if checked.len() > MAX_TAGS {
            return Err(AppError::InvalidInput);
        }
    }
    Ok(checked)
}

fn check_contact(
    name: Option<String>,
    email: Option<String>,
    phone: Option<String>,
    tags: Vec<String>,
) -> AppResult<Contact> {
    Ok(Contact {
        name,
        email: optional(email, normalize_email)?,
        phone: optional(phone, |text| {
            without_nul(validate_text(text, MAX_PHONE_LEN)?)
        })?,
        tags: check_tags(tags)?,
    })
}

fn check_party_name(name: Option<String>) -> AppResult<Option<String>> {
    optional(name, |text| {
        without_nul(validate_text(text, MAX_PARTY_NAME_LEN)?)
    })
}

fn check_address(address: Option<String>) -> AppResult<Option<String>> {
    optional(address, |text| {
        without_nul(validate_text(text, MAX_ADDRESS_LEN)?)
    })
}

/// `hosts` are the guests that are not a plus one. `all` also counts each plus one.
fn check_guest_count(hosts: usize, all: usize) -> AppResult<()> {
    if hosts == 0 || all > MAX_GUESTS_PER_PARTY {
        Err(AppError::InvalidInput)
    } else {
        Ok(())
    }
}

fn guest_model(
    id: Uuid,
    party_id: Uuid,
    position: usize,
    host: Option<Uuid>,
    contact: Contact,
) -> guests::Model {
    guests::Model {
        id,
        party_id,
        // A party has 50 guests or fewer.
        position: position as i32,
        name: contact.name,
        email: contact.email,
        phone: contact.phone,
        tags: contact.tags,
        plus_one_of_guest_id: host,
    }
}

/// Give the ID of one guest of a `PUT` body. An ID must be a guest of the party with the
/// same host, and the body can use it only one time. No ID gives a new ID.
fn claim(
    old: &mut HashMap<Uuid, Option<Uuid>>,
    id: Option<Uuid>,
    host: Option<Uuid>,
) -> AppResult<Uuid> {
    match id {
        None => Ok(Uuid::now_v7()),
        Some(id) if old.remove(&id) == Some(host) => Ok(id),
        Some(_) => Err(AppError::InvalidInput),
    }
}

/// All parties of the tenant, in the order that a member added them.
async fn load_parties(db: &DatabaseConnection, tenant_id: Uuid) -> AppResult<Vec<Party>> {
    // Read the guests with a join. A list of party IDs can be too long for one statement.
    let guest_rows = guests::Entity::find()
        .inner_join(parties::Entity)
        .filter(parties::Column::TenantId.eq(tenant_id))
        .order_by_asc(guests::Column::Position)
        .all(db)
        .await?;
    let mut by_party: HashMap<Uuid, Vec<guests::Model>> = HashMap::new();
    for row in guest_rows {
        by_party.entry(row.party_id).or_default().push(row);
    }
    // A UUID v7 grows with time, so the ID gives the order.
    let party_rows = parties::Entity::find()
        .filter(parties::Column::TenantId.eq(tenant_id))
        .order_by_asc(parties::Column::Id)
        .all(db)
        .await?;
    Ok(party_rows
        .into_iter()
        .map(|row| Party {
            id: row.id,
            name: row.name,
            tags: row.tags,
            address: row.address,
            invite_token: row.invite_token,
            guests: Guest::nest(by_party.remove(&row.id).unwrap_or_default()),
        })
        .collect())
}

#[utoipa::path(get, path = "/{tenant_id}/parties", operation_id = "listParties", tag = "parties", params(("tenant_id" = Uuid, Path)),
    security(("session" = [])), responses(
    (status = 200, description = "All parties of the tenant.", body = Vec<Party>),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn list_parties(
    State(state): State<AppState>,
    member: TenantMember,
) -> AppResult<Json<Vec<Party>>> {
    Ok(Json(load_parties(&state.db, member.tenant.id).await?))
}

/// Add parties. The API saves all of them or none of them.
#[utoipa::path(post, path = "/{tenant_id}/parties", operation_id = "createParties", tag = "parties",
    params(("tenant_id" = Uuid, Path)), request_body = CreatePartiesBody,
    security(("session" = [])), responses(
    (status = 201, description = "The new parties.", body = Vec<Party>),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn create_parties(
    State(state): State<AppState>,
    member: TenantMember,
    ApiJson(body): ApiJson<CreatePartiesBody>,
) -> AppResult<(StatusCode, Json<Vec<Party>>)> {
    if body.parties.is_empty() || body.parties.len() > MAX_PARTIES_PER_REQUEST {
        return Err(AppError::InvalidInput);
    }
    let now = Utc::now().fixed_offset();
    let mut party_rows = Vec::new();
    let mut guest_rows = Vec::new();
    let mut made = Vec::new();
    for party in body.parties {
        let hosts = party.guests.len();
        let all = hosts
            + party
                .guests
                .iter()
                .map(|guest| guest.plus_ones.len())
                .sum::<usize>();
        check_guest_count(hosts, all)?;
        let name = check_party_name(party.name)?;
        let tags = check_tags(party.tags)?;
        let address = check_address(party.address)?;
        // Make the IDs in body order.
        let party_id = Uuid::now_v7();
        let invite_token = new_invite_link_token();
        // A host comes before its plus ones. The database needs the host first.
        let mut members = Vec::new();
        for guest in party.guests {
            let host_id = Uuid::now_v7();
            let host_name = Some(check_name(&guest.name)?);
            let contact = check_contact(host_name, guest.email, guest.phone, guest.tags)?;
            members.push(guest_model(host_id, party_id, members.len(), None, contact));
            for plus_one in guest.plus_ones {
                let name = optional(plus_one.name, check_name)?;
                let contact = check_contact(name, plus_one.email, plus_one.phone, plus_one.tags)?;
                let id = Uuid::now_v7();
                members.push(guest_model(
                    id,
                    party_id,
                    members.len(),
                    Some(host_id),
                    contact,
                ));
            }
        }
        guest_rows.extend(
            members
                .iter()
                .cloned()
                .map(IntoActiveModel::into_active_model),
        );
        party_rows.push(
            parties::Model {
                id: party_id,
                tenant_id: member.tenant.id,
                name: name.clone(),
                tags: tags.clone(),
                address: address.clone(),
                invite_token: invite_token.clone(),
                created_at: now,
                updated_at: now,
            }
            .into_active_model(),
        );
        made.push(Party {
            id: party_id,
            name,
            tags,
            address,
            invite_token,
            guests: Guest::nest(members),
        });
    }
    let txn = state.db.begin().await?;
    parties::Entity::insert_many(party_rows).exec(&txn).await?;
    let mut guest_rows = guest_rows.into_iter().peekable();
    while guest_rows.peek().is_some() {
        let chunk: Vec<_> = guest_rows.by_ref().take(GUESTS_PER_INSERT).collect();
        guests::Entity::insert_many(chunk).exec(&txn).await?;
    }
    txn.commit().await?;
    Ok((StatusCode::CREATED, Json(made)))
}

/// Replace the name, the tags, the address and the guests of a party.
#[utoipa::path(put, path = "/{tenant_id}/parties/{party_id}", operation_id = "updateParty", tag = "parties",
    params(("tenant_id" = Uuid, Path), ("party_id" = Uuid, Path)), request_body = UpdatePartyBody,
    security(("session" = [])), responses(
    (status = 200, description = "The saved party.", body = Party),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn update_party(
    State(state): State<AppState>,
    member: TenantMember,
    Path((_, party_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<UpdatePartyBody>,
) -> AppResult<Json<Party>> {
    let party_id: Uuid = party_id.parse().map_err(|_| AppError::NotFound)?;
    let hosts = body.guests.len();
    let all = hosts
        + body
            .guests
            .iter()
            .map(|guest| guest.plus_ones.len())
            .sum::<usize>();
    check_guest_count(hosts, all)?;
    let name = check_party_name(body.name)?;
    let tags = check_tags(body.tags)?;
    let address = check_address(body.address)?;

    let txn = state.db.begin().await?;
    // The row lock makes two saves of one party occur one after the other.
    let party = parties::Entity::find_by_id(party_id)
        .filter(parties::Column::TenantId.eq(member.tenant.id))
        .lock(LockType::Update)
        .one(&txn)
        .await?
        .ok_or(AppError::NotFound)?;
    // Each guest of the party, with its host.
    let mut old: HashMap<Uuid, Option<Uuid>> = guests::Entity::find()
        .filter(guests::Column::PartyId.eq(party_id))
        .all(&txn)
        .await?
        .into_iter()
        .map(|guest| (guest.id, guest.plus_one_of_guest_id))
        .collect();

    let mut rows = Vec::new();
    let mut kept = Vec::new();
    let mut added = Vec::new();
    for guest in body.guests {
        let host_name = Some(check_name(&guest.name)?);
        let contact = check_contact(host_name, guest.email, guest.phone, guest.tags)?;
        let host_id = claim(&mut old, guest.id, None)?;
        let row = guest_model(host_id, party_id, rows.len(), None, contact);
        if guest.id.is_some() {
            kept.push(row.clone());
        } else {
            added.push(row.clone());
        }
        rows.push(row);
        for plus_one in guest.plus_ones {
            let name = optional(plus_one.name, check_name)?;
            let contact = check_contact(name, plus_one.email, plus_one.phone, plus_one.tags)?;
            let id = claim(&mut old, plus_one.id, Some(host_id))?;
            let row = guest_model(id, party_id, rows.len(), Some(host_id), contact);
            if plus_one.id.is_some() {
                kept.push(row.clone());
            } else {
                added.push(row.clone());
            }
            rows.push(row);
        }
    }
    // The IDs that stay in `old` are not in the body.
    if !old.is_empty() {
        guests::Entity::delete_many()
            .filter(guests::Column::Id.is_in(old.into_keys()))
            .exec(&txn)
            .await?;
    }
    for row in kept {
        row.into_active_model().reset_all().update(&txn).await?;
    }
    if !added.is_empty() {
        guests::Entity::insert_many(
            added
                .iter()
                .cloned()
                .map(IntoActiveModel::into_active_model),
        )
        .exec(&txn)
        .await?;
    }
    // A new plus one gets the invites of its host. A new guest gets none.
    for row in &added {
        if let Some(host_id) = row.plus_one_of_guest_id {
            events::copy_invites(&txn, host_id, row.id).await?;
        }
    }
    let invite_token = party.invite_token.clone();
    let mut active = party.into_active_model();
    active.name = Set(name.clone());
    active.tags = Set(tags.clone());
    active.address = Set(address.clone());
    active.updated_at = Set(Utc::now().fixed_offset());
    active.update(&txn).await?;
    txn.commit().await?;

    Ok(Json(Party {
        id: party_id,
        name,
        tags,
        address,
        invite_token,
        guests: Guest::nest(rows),
    }))
}

#[utoipa::path(delete, path = "/{tenant_id}/parties/{party_id}", operation_id = "deleteParty", tag = "parties",
    params(("tenant_id" = Uuid, Path), ("party_id" = Uuid, Path)),
    security(("session" = [])), responses(
    (status = 204, description = "The party and its guests are gone."),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn delete_party(
    State(state): State<AppState>,
    member: TenantMember,
    Path((_, party_id)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    let party_id: Uuid = party_id.parse().map_err(|_| AppError::NotFound)?;
    let result = parties::Entity::delete_many()
        .filter(parties::Column::Id.eq(party_id))
        .filter(parties::Column::TenantId.eq(member.tenant.id))
        .exec(&state.db)
        .await?;
    if result.rows_affected == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
