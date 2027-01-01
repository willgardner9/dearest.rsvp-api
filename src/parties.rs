//! The guest list of a tenant: parties and their guests. A member calls these routes.
//!
//! The guest list holds personal data. Do not write it to a log. The internal port gives
//! only the IDs and names of one party to a guest. See `identify`.

use std::collections::{HashMap, HashSet};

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
    json::ApiJson,
};

const MAX_PARTIES_PER_REQUEST: usize = 500;
const MAX_GUESTS_PER_PARTY: usize = 50;
const MAX_PHONE_LEN: usize = 40;
const MAX_ADDRESS_LEN: usize = 500;
/// Postgres accepts 65,535 values in one statement. A guest has 6 values.
const GUESTS_PER_INSERT: usize = 1_000;

pub fn tenant_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_parties, create_parties))
        .routes(routes!(update_party, delete_party))
}

// Serde reads an `Option` field that is not in the body as `None`. `deserialize_with`
// makes a missing field an error, so a client cannot remove a value by accident.
#[derive(Deserialize, ToSchema)]
struct NewGuest {
    name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    email: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    phone: Option<String>,
}

#[derive(Deserialize, ToSchema)]
struct NewParty {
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
}

#[derive(Deserialize, ToSchema)]
struct UpdatePartyBody {
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    address: Option<String>,
    guests: Vec<GuestInput>,
}

/// The checked fields of one guest.
struct Contact {
    name: String,
    email: Option<String>,
    phone: Option<String>,
}

/// Give `None` for no text and for blank text. Else check the text with `check`.
fn optional(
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

fn check_contact(name: &str, email: Option<String>, phone: Option<String>) -> AppResult<Contact> {
    Ok(Contact {
        name: without_nul(validate_name(name)?)?,
        email: optional(email, normalize_email)?,
        phone: optional(phone, |text| {
            without_nul(validate_text(text, MAX_PHONE_LEN)?)
        })?,
    })
}

fn check_address(address: Option<String>) -> AppResult<Option<String>> {
    optional(address, |text| {
        without_nul(validate_text(text, MAX_ADDRESS_LEN)?)
    })
}

fn check_guest_count(count: usize) -> AppResult<()> {
    if count == 0 || count > MAX_GUESTS_PER_PARTY {
        Err(AppError::InvalidInput)
    } else {
        Ok(())
    }
}

fn guest_model(id: Uuid, party_id: Uuid, position: usize, contact: Contact) -> guests::Model {
    guests::Model {
        id,
        party_id,
        // A party has 50 guests or fewer.
        position: position as i32,
        name: contact.name,
        email: contact.email,
        phone: contact.phone,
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
    let mut by_party: HashMap<Uuid, Vec<Guest>> = HashMap::new();
    for row in guest_rows {
        by_party.entry(row.party_id).or_default().push(row.into());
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
            address: row.address,
            invite_token: row.invite_token,
            guests: by_party.remove(&row.id).unwrap_or_default(),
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
        check_guest_count(party.guests.len())?;
        let address = check_address(party.address)?;
        // Make the IDs in body order.
        let party_id = Uuid::now_v7();
        let invite_token = new_invite_link_token();
        let mut members = Vec::new();
        for (position, guest) in party.guests.into_iter().enumerate() {
            let contact = check_contact(&guest.name, guest.email, guest.phone)?;
            let row = guest_model(Uuid::now_v7(), party_id, position, contact);
            members.push(Guest::from(row.clone()));
            guest_rows.push(row.into_active_model());
        }
        party_rows.push(
            parties::Model {
                id: party_id,
                tenant_id: member.tenant.id,
                address: address.clone(),
                invite_token: invite_token.clone(),
                created_at: now,
                updated_at: now,
            }
            .into_active_model(),
        );
        made.push(Party {
            id: party_id,
            address,
            invite_token,
            guests: members,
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

/// Replace the address and the guests of a party.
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
    check_guest_count(body.guests.len())?;
    let address = check_address(body.address)?;
    let checked = body
        .guests
        .into_iter()
        .map(|guest| {
            let contact = check_contact(&guest.name, guest.email, guest.phone)?;
            Ok((guest.id, contact))
        })
        .collect::<AppResult<Vec<_>>>()?;

    let txn = state.db.begin().await?;
    // The row lock makes two saves of one party occur one after the other.
    let party = parties::Entity::find_by_id(party_id)
        .filter(parties::Column::TenantId.eq(member.tenant.id))
        .lock(LockType::Update)
        .one(&txn)
        .await?
        .ok_or(AppError::NotFound)?;
    let mut old: HashSet<Uuid> = guests::Entity::find()
        .filter(guests::Column::PartyId.eq(party_id))
        .all(&txn)
        .await?
        .into_iter()
        .map(|guest| guest.id)
        .collect();
    let mut kept = Vec::new();
    let mut added = Vec::new();
    for (position, (id, contact)) in checked.into_iter().enumerate() {
        match id {
            // `remove` also rejects an ID that the body has two times.
            Some(id) if old.remove(&id) => {
                kept.push(guest_model(id, party_id, position, contact));
            }
            Some(_) => return Err(AppError::InvalidInput),
            None => added.push(guest_model(Uuid::now_v7(), party_id, position, contact)),
        }
    }
    // The IDs that stay in `old` are not in the body.
    if !old.is_empty() {
        guests::Entity::delete_many()
            .filter(guests::Column::Id.is_in(old))
            .exec(&txn)
            .await?;
    }
    for row in &kept {
        row.clone()
            .into_active_model()
            .reset_all()
            .update(&txn)
            .await?;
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
    let invite_token = party.invite_token.clone();
    let mut active = party.into_active_model();
    active.address = Set(address.clone());
    active.updated_at = Set(Utc::now().fixed_offset());
    active.update(&txn).await?;
    txn.commit().await?;

    let mut rows: Vec<_> = kept.into_iter().chain(added).collect();
    rows.sort_by_key(|row| row.position);
    Ok(Json(Party {
        id: party_id,
        address,
        invite_token,
        guests: rows.into_iter().map(Guest::from).collect(),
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
