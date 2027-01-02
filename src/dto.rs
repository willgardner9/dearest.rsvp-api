//! The JSON bodies that handlers return.

use std::collections::HashMap;

use chrono::{DateTime, FixedOffset, NaiveDate};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::entities::{
    event_questions::{self, QuestionKind},
    guests, rsvps,
    sites::SecurityLevel,
    tenants, wedding_events,
};

/// The current user and the tenants of the user.
#[derive(Serialize, ToSchema)]
pub struct Me {
    pub user: MeUser,
    pub memberships: Vec<MembershipSummary>,
}

#[derive(Serialize, ToSchema)]
pub struct MeUser {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    pub email_verified: bool,
}

#[derive(Serialize, ToSchema)]
pub struct MembershipSummary {
    pub tenant_id: Uuid,
    pub tenant_name: String,
}

#[derive(Serialize, ToSchema)]
pub struct Tenant {
    pub id: Uuid,
    pub name: String,
    /// The calendar day of the wedding. It has no time zone.
    #[schema(required = true)]
    pub wedding_date: Option<NaiveDate>,
}

impl From<tenants::Model> for Tenant {
    fn from(model: tenants::Model) -> Self {
        Self {
            id: model.id,
            name: model.name,
            wedding_date: model.wedding_date,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct Member {
    pub user_id: Uuid,
    pub name: String,
    pub email: String,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedInvite {
    pub id: Uuid,
    pub email: String,
    pub expires_at: DateTime<FixedOffset>,
}

#[derive(Serialize, ToSchema)]
pub struct Invite {
    pub id: Uuid,
    pub email: String,
    #[schema(required = true)]
    pub invited_by_name: Option<String>,
    pub expires_at: DateTime<FixedOffset>,
}

#[derive(Serialize, ToSchema)]
pub struct InvitePreview {
    pub tenant_id: Uuid,
    pub tenant_name: String,
    pub inviter_name: String,
    pub email: String,
    pub account_exists: bool,
}

#[derive(Serialize, ToSchema)]
pub struct AcceptedInvite {
    pub tenant_id: Uuid,
}

/// One or more guests who get one invitation.
#[derive(Serialize, ToSchema)]
pub struct Party {
    pub id: Uuid,
    #[schema(required = true)]
    pub name: Option<String>,
    pub tags: Vec<String>,
    #[schema(required = true)]
    pub address: Option<String>,
    /// The token of the personal invite link of this party.
    pub invite_token: String,
    pub guests: Vec<Guest>,
}

#[derive(Serialize, ToSchema)]
pub struct Guest {
    pub id: Uuid,
    pub name: String,
    #[schema(required = true)]
    pub email: Option<String>,
    #[schema(required = true)]
    pub phone: Option<String>,
    pub tags: Vec<String>,
    pub plus_ones: Vec<PlusOne>,
}

/// A person that a guest brings.
#[derive(Serialize, ToSchema)]
pub struct PlusOne {
    pub id: Uuid,
    /// `null` until the name is known.
    #[schema(required = true)]
    pub name: Option<String>,
    #[schema(required = true)]
    pub email: Option<String>,
    #[schema(required = true)]
    pub phone: Option<String>,
    pub tags: Vec<String>,
}

impl Guest {
    /// Put each plus one below its host. `rows` are the guests of one party, in order.
    pub fn nest(rows: Vec<guests::Model>) -> Vec<Self> {
        let (plus_ones, hosts): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .partition(|row| row.plus_one_of_guest_id.is_some());
        let mut by_host: HashMap<Uuid, Vec<PlusOne>> = HashMap::new();
        for row in plus_ones {
            if let Some(host) = row.plus_one_of_guest_id {
                by_host.entry(host).or_default().push(PlusOne {
                    id: row.id,
                    name: row.name,
                    email: row.email,
                    phone: row.phone,
                    tags: row.tags,
                });
            }
        }
        hosts
            .into_iter()
            .map(|row| Self {
                id: row.id,
                // The database gives a name to each guest that is not a plus one.
                name: row.name.unwrap_or_default(),
                email: row.email,
                phone: row.phone,
                tags: row.tags,
                plus_ones: by_host.remove(&row.id).unwrap_or_default(),
            })
            .collect()
    }
}

/// One event of a wedding, with the guests that the couple invites to it.
#[derive(Serialize, ToSchema)]
pub struct WeddingEvent {
    pub id: Uuid,
    pub name: String,
    /// The calendar day of the event. It has no time zone.
    #[schema(required = true)]
    pub date: Option<NaiveDate>,
    /// `HH:MM`, the local time of the place.
    #[schema(required = true)]
    pub start_time: Option<String>,
    /// The IANA name of the time zone of the place, such as `Europe/London`.
    pub time_zone: String,
    #[schema(required = true)]
    pub place: Option<String>,
    #[schema(required = true)]
    pub note: Option<String>,
    pub guest_ids: Vec<Uuid>,
    /// The questions to each guest who comes, in order.
    pub questions: Vec<EventQuestion>,
}

impl WeddingEvent {
    pub fn new(
        model: wedding_events::Model,
        guest_ids: Vec<Uuid>,
        questions: Vec<EventQuestion>,
    ) -> Self {
        Self {
            id: model.id,
            name: model.name,
            date: model.date,
            start_time: model
                .start_time
                .map(|time| time.format("%H:%M").to_string()),
            time_zone: model.time_zone,
            place: model.place,
            note: model.note,
            guest_ids,
            questions,
        }
    }
}

/// One question of an event.
#[derive(Serialize, ToSchema)]
pub struct EventQuestion {
    pub id: Uuid,
    pub kind: QuestionKind,
    pub label: String,
    pub required: bool,
    /// The options of a `choice` question, in order. A `text` question has none.
    pub options: Vec<QuestionOption>,
}

/// One option of a `choice` question. The database also stores this form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct QuestionOption {
    pub id: Uuid,
    pub label: String,
}

impl From<event_questions::Model> for EventQuestion {
    fn from(model: event_questions::Model) -> Self {
        Self {
            id: model.id,
            kind: model.kind,
            label: model.label,
            required: model.required,
            options: model.options.0,
        }
    }
}

/// The reply of one invited guest to one event.
#[derive(Serialize, ToSchema)]
pub struct EventReply {
    pub guest_id: Uuid,
    pub attending: bool,
    /// The time of the last save of the reply.
    pub updated_at: DateTime<FixedOffset>,
    /// The answers, by the ID of the question. For a `choice` question, the value is the
    /// ID of the option.
    pub answers: HashMap<Uuid, String>,
}

impl EventReply {
    pub fn new(model: rsvps::Model, answers: HashMap<Uuid, String>) -> Self {
        Self {
            guest_id: model.guest_id,
            attending: model.attending,
            updated_at: model.updated_at,
            answers,
        }
    }
}

/// The settings, the dates and the draft of a site. It has no `Debug`, so a log statement
/// cannot print the password.
#[derive(Serialize, ToSchema)]
pub struct Site {
    pub slug: String,
    pub security_level: SecurityLevel,
    /// The password of the site. The site keeps it also at the level `open`.
    #[schema(required = true)]
    pub password: Option<String>,
    /// The time of the last save of the draft.
    pub updated_at: DateTime<FixedOffset>,
    #[schema(required = true)]
    pub published_at: Option<DateTime<FixedOffset>>,
    /// The document that the members edit.
    #[schema(value_type = Object)]
    pub draft: serde_json::Value,
}

/// The dates of a site after a draft save or a publish.
#[derive(Serialize, ToSchema)]
pub struct SiteVersions {
    /// The time of the last save of the draft.
    pub updated_at: DateTime<FixedOffset>,
    #[schema(required = true)]
    pub published_at: Option<DateTime<FixedOffset>>,
}

/// The site of a tenant. `site` is null before the first save.
#[derive(Serialize, ToSchema)]
pub struct SiteState {
    #[schema(required = true)]
    pub site: Option<Site>,
}

#[derive(Serialize, ToSchema)]
pub struct Health {
    pub status: String,
    pub db: String,
}
