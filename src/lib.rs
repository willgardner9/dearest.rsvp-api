pub mod auth;
pub mod cleanup;
pub mod config;
pub mod dto;
pub mod email;
pub mod entities;
pub mod error;
pub mod events;
pub mod identify;
pub mod internal;
pub mod invites;
pub mod json;
pub mod openapi;
pub mod parties;
pub mod questions;
pub mod rate_limit;
pub mod rsvps;
pub mod sites;
pub mod tenants;

use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{MatchedPath, Request, State},
    http::{Method, StatusCode, header},
    middleware,
    routing::get,
};
use sea_orm::{ConnectionTrait, DatabaseConnection};
use tokio_util::task::TaskTracker;
use tower_http::{cors::CorsLayer, trace::TraceLayer};

use crate::{config::Config, dto::Health, email::EmailSender, rate_limit::RateLimits};

#[derive(Clone)]
pub struct AppState {
    pub db: DatabaseConnection,
    pub config: Arc<Config>,
    pub email: Arc<dyn EmailSender>,
    /// Tracks background tasks, for example email sends. `main` waits for them on shutdown.
    pub tasks: TaskTracker,
    pub limits: Arc<RateLimits>,
}

impl AppState {
    pub fn new(db: DatabaseConnection, config: Config, email: Arc<dyn EmailSender>) -> Self {
        Self {
            db,
            config: Arc::new(config),
            email,
            tasks: TaskTracker::new(),
            limits: Arc::new(RateLimits::new()),
        }
    }
}

/// Build the router. Only a browser on one of `cors_allowed_origins` may call the API.
pub fn app(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(state.config.cors_allowed_origins.clone())
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION])
        .allow_credentials(true)
        .max_age(Duration::from_secs(3600));

    let (router, spec) = openapi::router_and_spec();
    router
        // Clients make their code from this document. See the README.
        .route("/openapi.json", get(move || async move { Json(spec) }))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::session::load_session,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::origin::check_origin,
        ))
        .with_state(state)
        .layer(TraceLayer::new_for_http().make_span_with(request_span))
        // CORS is the outer layer, so it answers a preflight request first.
        .layer(cors)
}

/// The span of a request in the log. It holds the route template, not the URI: a path
/// can hold a secret invite token. The public router and the internal router use it.
fn request_span(request: &Request) -> tracing::Span {
    let path = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("<unmatched>", MatchedPath::as_str);
    tracing::debug_span!("request", method = %request.method(), path)
}

#[utoipa::path(get, path = "/health", operation_id = "getHealth", tag = "health", responses(
    (status = 200, description = "The API and the database are up.", body = Health),
    (status = 500, description = "internal", body = error::ErrorBody),
    (status = 503, description = "The database is down.", body = Health),
))]
async fn health(State(state): State<AppState>) -> (StatusCode, Json<Health>) {
    match state.db.execute_unprepared("SELECT 1").await {
        Ok(_) => (
            StatusCode::OK,
            Json(Health {
                status: "ok".into(),
                db: "up".into(),
            }),
        ),
        Err(err) => {
            tracing::error!("health check db error: {err}");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(Health {
                    status: "degraded".into(),
                    db: "down".into(),
                }),
            )
        }
    }
}
