//! The JSON bodies that handlers return.

use chrono::{DateTime, FixedOffset, NaiveDate};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::entities::{guests, sites::SecurityLevel, tenants};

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
}

impl From<guests::Model> for Guest {
    fn from(model: guests::Model) -> Self {
        Self {
            id: model.id,
            name: model.name,
            email: model.email,
            phone: model.phone,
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
