//! The routes of the internal port. The `sites` server calls them over the private network.
//!
//! A response holds the site password and the gated pages. Do not add these routes to
//! the public router. Do not write a response body to a log.

use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use chrono::{DateTime, FixedOffset, NaiveDate};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde::Serialize;
use serde_json::Value;
use tower_http::trace::TraceLayer;

use crate::{
    AppState,
    entities::{
        sites::{self, SecurityLevel},
        tenants,
    },
    error::{AppError, AppResult},
};

/// Build the router of the internal port. It has no session layer and no CORS layer.
pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/internal/sites/{slug}", get(published_site))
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
