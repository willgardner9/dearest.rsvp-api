//! How a guest proves which party they are. Each way ends with a party, so events and
//! replies do not depend on the way. The `sites` server calls these on the internal port.
//!
//! A guest sees only IDs and names. Do not add contact details or the address.

use std::collections::HashSet;

use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder};
use serde::Serialize;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use uuid::Uuid;

use crate::{
    entities::{guests, parties},
    error::{AppError, AppResult},
};

/// A party as a guest sees it.
#[derive(Serialize)]
pub struct GuestParty {
    id: Uuid,
    guests: Vec<PartyGuest>,
}

#[derive(Serialize)]
struct PartyGuest {
    id: Uuid,
    name: String,
    plus_ones: Vec<PartyPlusOne>,
}

#[derive(Serialize)]
struct PartyPlusOne {
    id: Uuid,
    /// `null` until the name is known.
    name: Option<String>,
}

/// The party of a personal invite link.
pub async fn by_invite_token(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    token: &str,
) -> AppResult<GuestParty> {
    let party = parties::Entity::find()
        .filter(parties::Column::TenantId.eq(tenant_id))
        .filter(parties::Column::InviteToken.eq(token))
        .one(db)
        .await?
        .ok_or(AppError::NotFound)?;
    load(db, vec![party.id])
        .await?
        .pop()
        .ok_or(AppError::NotFound)
}

/// The parties that have a guest with this full name. A part of a name matches nothing.
pub async fn by_name(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    name: &str,
) -> AppResult<Vec<GuestParty>> {
    let wanted = fold(name);
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    // Postgres cannot ignore accents without an extension, so compare the names here.
    let ids: HashSet<Uuid> = guests::Entity::find()
        .inner_join(parties::Entity)
        .filter(parties::Column::TenantId.eq(tenant_id))
        .all(db)
        .await?
        .into_iter()
        .filter(|guest| {
            guest
                .name
                .as_deref()
                .is_some_and(|name| fold(name) == wanted)
        })
        .map(|guest| guest.party_id)
        .collect();
    load(db, ids.into_iter().collect()).await
}

/// The parties with these IDs, in the order that a member added them.
async fn load(db: &DatabaseConnection, ids: Vec<Uuid>) -> AppResult<Vec<GuestParty>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut rows = guests::Entity::find()
        .filter(guests::Column::PartyId.is_in(ids))
        // A UUID v7 grows with time, so the party ID gives the order.
        .order_by_asc(guests::Column::PartyId)
        .order_by_asc(guests::Column::Position)
        .all(db)
        .await?
        .into_iter()
        .peekable();
    let mut found = Vec::new();
    while let Some(first) = rows.peek() {
        let id = first.party_id;
        let mut members: Vec<PartyGuest> = Vec::new();
        while let Some(row) = rows.next_if(|row| row.party_id == id) {
            match row.plus_one_of_guest_id {
                // A host has a lower position than its plus ones, so it is here already.
                Some(host) => {
                    if let Some(guest) = members.iter_mut().find(|guest| guest.id == host) {
                        guest.plus_ones.push(PartyPlusOne {
                            id: row.id,
                            name: row.name,
                        });
                    }
                }
                None => members.push(PartyGuest {
                    id: row.id,
                    // The database gives a name to each guest that is not a plus one.
                    name: row.name.unwrap_or_default(),
                    plus_ones: Vec::new(),
                }),
            }
        }
        found.push(GuestParty {
            id,
            guests: members,
        });
    }
    Ok(found)
}

/// The form of a name for a comparison: no accents, lower case and single spaces.
fn fold(name: &str) -> String {
    let plain: String = name
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        // A phone types a curly apostrophe.
        .map(|c| if c == '\u{2019}' { '\'' } else { c })
        .flat_map(char::to_lowercase)
        .collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}
