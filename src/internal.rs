//! The routes of the internal port. The `sites` server calls them over the private network.
//!
//! A response holds the site password, the gated pages or the names of guests. Do not add
//! these routes to the public router. Do not write a body to a log.

use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{get, post},
};
use chrono::{DateTime, FixedOffset, NaiveDate};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tower_http::trace::TraceLayer;

use crate::{
    AppState,
    entities::{
        sites::{self, SecurityLevel},
        tenants,
    },
    error::{AppError, AppResult},
    identify::{self, GuestParty},
    json::ApiJson,
    rsvps::{self, PartyRsvp, SaveError, SaveRsvpBody},
};
use uuid::Uuid;

/// Build the router of the internal port. It has no session layer and no CORS layer.
pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/internal/sites/{slug}", get(published_site))
        .route("/internal/sites/{slug}/invites/{token}", get(party_by_link))
        .route("/internal/sites/{slug}/party-lookup", post(party_by_name))
        .route(
            "/internal/sites/{slug}/parties/{party_id}/rsvp",
            get(party_rsvp).put(save_party_rsvp),
        )
        .with_state(state)
        .layer(TraceLayer::new_for_http().make_span_with(crate::request_span))
}

/// The data that the `sites` server needs to show a site. It has no `Debug`, so a log
/// statement cannot print the password.
#[derive(Serialize)]
struct PublishedSite {
    document: Value,
    published_at: DateTime<FixedOffset>,
    security_level: SecurityLevel,
    password: Option<String>,
    /// The name of the tenant.
    name: String,
    wedding_date: Option<NaiveDate>,
}

/// The published site with this slug. A draft is never in the response.
async fn published_site(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<PublishedSite>> {
    let (site, tenant) = sites::Entity::find()
        .filter(sites::Column::Slug.eq(slug))
        .find_also_related(tenants::Entity)
        .one(&state.db)
        .await?
        .ok_or(AppError::NotFound)?;
    // A foreign key makes sure that each site has a tenant.
    let tenant = tenant.ok_or(AppError::NotFound)?;
    let (Some(document), Some(published_at)) = (site.published, site.published_at) else {
        return Err(AppError::NotFound);
    };
    Ok(Json(PublishedSite {
        document,
        published_at,
        security_level: site.security_level,
        password: site.password,
        name: tenant.name,
        wedding_date: tenant.wedding_date,
    }))
}

/// The tenant of a published site. An unpublished site has no guests yet.
async fn published_tenant(state: &AppState, slug: String) -> AppResult<Uuid> {
    sites::Entity::find()
        .filter(sites::Column::Slug.eq(slug))
        .filter(sites::Column::Published.is_not_null())
        .one(&state.db)
        .await?
        .map(|site| site.tenant_id)
        .ok_or(AppError::NotFound)
}

async fn party_by_link(
    State(state): State<AppState>,
    Path((slug, token)): Path<(String, String)>,
) -> AppResult<Json<GuestParty>> {
    let tenant_id = published_tenant(&state, slug).await?;
    let party = identify::by_invite_token(&state.db, tenant_id, &token).await?;
    Ok(Json(party))
}

#[derive(Deserialize)]
struct PartyLookupBody {
    name: String,
}

/// A `POST`, so that a name is never in a URL.
async fn party_by_name(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    ApiJson(body): ApiJson<PartyLookupBody>,
) -> AppResult<Json<Vec<GuestParty>>> {
    let tenant_id = published_tenant(&state, slug).await?;
    let found = identify::by_name(&state.db, tenant_id, &body.name).await?;
    Ok(Json(found))
}

async fn party_rsvp(
    State(state): State<AppState>,
    Path((slug, party_id)): Path<(String, String)>,
) -> AppResult<Json<PartyRsvp>> {
    let tenant_id = published_tenant(&state, slug).await?;
    let party_id: Uuid = party_id.parse().map_err(|_| AppError::NotFound)?;
    Ok(Json(rsvps::load(&state.db, tenant_id, party_id).await?))
}

async fn save_party_rsvp(
    State(state): State<AppState>,
    Path((slug, party_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<SaveRsvpBody>,
) -> Result<Json<PartyRsvp>, SaveError> {
    let tenant_id = published_tenant(&state, slug).await?;
    let party_id: Uuid = party_id.parse().map_err(|_| AppError::NotFound)?;
    Ok(Json(
        rsvps::save(&state.db, tenant_id, party_id, body).await?,
    ))
}
