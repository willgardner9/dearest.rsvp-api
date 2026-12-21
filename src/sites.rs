//! The site of a tenant: the slug and the documents that guests see.

use axum::{Json, extract::State};
use chrono::Utc;
use sea_orm::{
    EntityTrait, QuerySelect, Set, SqlErr, TransactionTrait,
    sea_query::{LockType, OnConflict},
};
use serde::Deserialize;
use serde_json::{Value, json};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    AppState,
    auth::extract::TenantMember,
    dto::{Site, SiteState},
    entities::{sites, tenants},
    error::{AppError, AppResult, ErrorBody},
    json::ApiJson,
};

const MIN_SLUG_LEN: usize = 3;
const MAX_SLUG_LEN: usize = 63;

/// Routes under `/tenants`: the site of one tenant. A member calls them.
pub fn tenant_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_site))
        .routes(routes!(update_site_settings))
}

/// Trim and lowercase a slug. It has 3 to 63 characters: `a` to `z`, `0` to `9`, and `-`.
/// A hyphen is not at the start or at the end, and two hyphens are not adjacent.
pub fn normalize_slug(input: &str) -> AppResult<String> {
    let slug = input.trim().to_lowercase();
    let valid = (MIN_SLUG_LEN..=MAX_SLUG_LEN).contains(&slug.len())
        && slug.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        });
    if valid {
        Ok(slug)
    } else {
        Err(AppError::InvalidInput)
    }
}

/// The document of a new site: a gate page and an empty home page.
pub fn default_document() -> Value {
    json!({
        "schemaVersion": 1,
        "theme": { "preset": "classic", "overrides": {} },
        "pages": [
            {
                "id": Uuid::now_v7().to_string(),
                "kind": "gate",
                "slug": "_gate",
                "title": "Welcome",
                "blocks": [],
            },
            {
                "id": Uuid::now_v7().to_string(),
                "kind": "page",
                "slug": "",
                "title": "Home",
                "blocks": [],
            },
        ],
    })
}

impl From<sites::Model> for Site {
    fn from(site: sites::Model) -> Self {
        Self {
            slug: site.slug,
            security_level: site.security_level,
            updated_at: site.updated_at,
            published_at: site.published_at,
        }
    }
}

#[utoipa::path(get, path = "/{tenant_id}/site", operation_id = "getSite", tag = "sites", params(("tenant_id" = Uuid, Path)),
    security(("session" = [])), responses(
    (status = 200, description = "The site, or null before the first save.", body = SiteState),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn get_site(
    State(state): State<AppState>,
    member: TenantMember,
) -> AppResult<Json<SiteState>> {
    let site = sites::Entity::find_by_id(member.tenant.id)
        .one(&state.db)
        .await?;
    Ok(Json(SiteState {
        site: site.map(Site::from),
    }))
}

#[derive(Deserialize, ToSchema)]
struct SiteSettingsBody {
    slug: String,
}

/// Save the settings of the site. The first save makes the site and publishes it.
#[utoipa::path(put, path = "/{tenant_id}/site/settings", operation_id = "updateSiteSettings", tag = "sites",
    params(("tenant_id" = Uuid, Path)), request_body = SiteSettingsBody,
    security(("session" = [])), responses(
    (status = 200, description = "The saved site.", body = Site),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 409, description = "slug_taken", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn update_site_settings(
    State(state): State<AppState>,
    member: TenantMember,
    ApiJson(body): ApiJson<SiteSettingsBody>,
) -> AppResult<Json<Site>> {
    let slug = normalize_slug(&body.slug)?;
    let txn = state.db.begin().await?;
    // The lock makes the saves of one tenant run one after the other. Without it, two
    // first saves can reject each other, with a unique violation or with a deadlock.
    // This lock does not stop the foreign key checks of other tables.
    tenants::Entity::find_by_id(member.tenant.id)
        .lock(LockType::NoKeyUpdate)
        .one(&txn)
        .await?
        .ok_or(AppError::NotFound)?;
    let now = Utc::now().fixed_offset();
    let document = default_document();
    // One statement makes the site, or changes only the slug of the existing site.
    // `updated_at` is the time of the last draft save, so the update does not change it.
    let saved = sites::Entity::insert(sites::ActiveModel {
        tenant_id: Set(member.tenant.id),
        slug: Set(slug),
        draft: Set(document.clone()),
        published: Set(Some(document)),
        updated_at: Set(now),
        published_at: Set(Some(now)),
        ..Default::default()
    })
    .on_conflict(
        OnConflict::column(sites::Column::TenantId)
            .update_column(sites::Column::Slug)
            .to_owned(),
    )
    .exec_with_returning(&txn)
    .await;
    let site = match saved {
        Ok(site) => site,
        // A different tenant holds the slug.
        Err(err) if matches!(err.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
            return Err(AppError::SlugTaken);
        }
        Err(err) => return Err(err.into()),
    };
    txn.commit().await?;
    Ok(Json(site.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AppError;

    #[test]
    fn normalize_slug_trims_and_lowercases() {
        assert_eq!(normalize_slug(" Alex-And-Sam ").unwrap(), "alex-and-sam");
    }

    #[test]
    fn normalize_slug_accepts_limits() {
        for good in ["abc", &"a".repeat(63), "2027-wedding"] {
            assert_eq!(normalize_slug(good).unwrap(), good);
        }
    }

    #[test]
    fn normalize_slug_rejects_bad_input() {
        for bad in [
            "",
            "ab",
            &"a".repeat(64),
            "-abc",
            "abc-",
            "a--b",
            "a_b",
            "a b",
            "alex&sam",
            "zoë-sam",
            "_assets",
            "a/b",
        ] {
            assert!(
                matches!(normalize_slug(bad), Err(AppError::InvalidInput)),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn default_document_has_one_gate_and_one_home_page() {
        let document = default_document();
        assert_eq!(document["schemaVersion"], 1);
        let pages = document["pages"].as_array().unwrap();
        let kinds: Vec<_> = pages.iter().map(|page| &page["kind"]).collect();
        assert_eq!(kinds, ["gate", "page"]);
        // A page slug of a couple cannot start with `_`, so the gate slug stays free.
        assert_eq!(pages[0]["slug"], "_gate");
        assert_eq!(pages[1]["slug"], "");
        assert_ne!(pages[0]["id"], pages[1]["id"]);
    }
}
