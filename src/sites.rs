//! The site of a tenant: the slug and the documents that guests see.

use axum::{Json, extract::State};
use chrono::{DateTime, FixedOffset, SubsecRound, TimeDelta, Utc};
use sea_orm::{
    ActiveModelTrait, DatabaseTransaction, EntityTrait, IntoActiveModel, QuerySelect, Set, SqlErr,
    TransactionTrait,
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
    dto::{Site, SiteState, SiteVersions},
    entities::{
        sites::{self, SecurityLevel},
        tenants,
    },
    error::{AppError, AppResult, ErrorBody},
    json::ApiJson,
};

const MIN_SLUG_LEN: usize = 3;
const MAX_SLUG_LEN: usize = 63;
const MAX_PASSWORD_CHARS: usize = 100;
/// The maximum size of a document, as compact JSON text.
pub const MAX_DOCUMENT_BYTES: usize = 512 * 1024;

/// Routes under `/tenants`: the site of one tenant. A member calls them.
pub fn tenant_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_site))
        .routes(routes!(update_site_settings))
        .routes(routes!(save_site_draft))
        .routes(routes!(publish_site))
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

/// Trim a site password. It has 1 to 100 characters and no control character.
pub fn normalize_password(input: &str) -> AppResult<String> {
    let password = input.trim();
    let valid = (1..=MAX_PASSWORD_CHARS).contains(&password.chars().count())
        && !password.chars().any(char::is_control);
    if valid {
        Ok(password.to_owned())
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

/// The API checks only the version and the size of a document. The web packages own
/// the rest of the format, so a new block type needs no API change.
fn check_document(document: &Value) -> AppResult<()> {
    if document.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        return Err(AppError::InvalidInput);
    }
    let bytes = serde_json::to_vec(document).map_err(anyhow::Error::from)?;
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(AppError::DocumentTooLarge);
    }
    // Postgres cannot store this character in JSONB.
    if has_nul(document) {
        return Err(AppError::InvalidInput);
    }
    Ok(())
}

/// Look in the parsed values. In the JSON text, a NUL character and a backslash before
/// `u0000` are hard to tell apart.
fn has_nul(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\0'),
        Value::Array(items) => items.iter().any(has_nul),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, value)| key.contains('\0') || has_nul(value)),
        _ => false,
    }
}

/// The time `now`, but always later than `old`. So a version never repeats, also if the
/// clock moves back. Postgres stores microseconds, so `now` has no nanoseconds.
fn after(now: DateTime<FixedOffset>, old: DateTime<FixedOffset>) -> DateTime<FixedOffset> {
    now.trunc_subsecs(6).max(old + TimeDelta::microseconds(1))
}

/// Read the site and lock its row until the transaction ends. So the version check and
/// the write occur as one step.
async fn locked_site(txn: &DatabaseTransaction, tenant_id: Uuid) -> AppResult<sites::Model> {
    sites::Entity::find_by_id(tenant_id)
        .lock(LockType::Update)
        .one(txn)
        .await?
        .ok_or(AppError::NotFound)
}

impl From<sites::Model> for SiteVersions {
    fn from(site: sites::Model) -> Self {
        Self {
            updated_at: site.updated_at,
            published_at: site.published_at,
        }
    }
}

impl From<sites::Model> for Site {
    fn from(site: sites::Model) -> Self {
        Self {
            slug: site.slug,
            security_level: site.security_level,
            password: site.password,
            updated_at: site.updated_at,
            published_at: site.published_at,
            draft: site.draft,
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
    /// The first save must have it.
    slug: Option<String>,
    /// The API does not accept `pin`.
    security_level: Option<SecurityLevel>,
    password: Option<String>,
}

/// Save the settings of the site. The first save makes the site and publishes it.
/// A field that is not in the body does not change.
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
    let slug = body.slug.as_deref().map(normalize_slug).transpose()?;
    let password = body
        .password
        .as_deref()
        .map(normalize_password)
        .transpose()?;
    if body.security_level == Some(SecurityLevel::Pin) {
        return Err(AppError::InvalidInput);
    }
    let txn = state.db.begin().await?;
    // The lock makes the saves of one tenant run one after the other. Without it, two
    // first saves can reject each other, with a unique violation or with a deadlock.
    // This lock does not stop the foreign key checks of other tables.
    tenants::Entity::find_by_id(member.tenant.id)
        .lock(LockType::NoKeyUpdate)
        .one(&txn)
        .await?
        .ok_or(AppError::NotFound)?;
    // Read the site after the lock. So the values that the body does not have come from
    // the last save.
    let site = sites::Entity::find_by_id(member.tenant.id)
        .one(&txn)
        .await?;
    let (old_slug, old_level, old_password) = match site {
        Some(site) => (Some(site.slug), Some(site.security_level), site.password),
        None => (None, None, None),
    };
    let slug = slug.or(old_slug).ok_or(AppError::InvalidInput)?;
    let security_level = body
        .security_level
        .or(old_level)
        .unwrap_or(SecurityLevel::Open);
    let password = password.or(old_password);
    if security_level == SecurityLevel::Password && password.is_none() {
        return Err(AppError::InvalidInput);
    }
    let now = Utc::now().fixed_offset();
    let document = default_document();
    // One statement makes the site, or changes only the settings of the existing site.
    // `updated_at` is the time of the last draft save, so the update does not change it.
    let saved = sites::Entity::insert(sites::ActiveModel {
        tenant_id: Set(member.tenant.id),
        slug: Set(slug),
        security_level: Set(security_level),
        password: Set(password),
        draft: Set(document.clone()),
        published: Set(Some(document)),
        updated_at: Set(now),
        published_at: Set(Some(now)),
    })
    .on_conflict(
        OnConflict::column(sites::Column::TenantId)
            .update_columns([
                sites::Column::Slug,
                sites::Column::SecurityLevel,
                sites::Column::Password,
            ])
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

#[derive(Deserialize, ToSchema)]
struct SiteDraftBody {
    #[schema(value_type = Object)]
    draft: Value,
    /// The `updated_at` of the draft that this draft comes from.
    updated_at: DateTime<FixedOffset>,
}

/// Save the draft of the site. Guests do not see it before a publish.
#[utoipa::path(put, path = "/{tenant_id}/site/draft", operation_id = "saveSiteDraft", tag = "sites",
    params(("tenant_id" = Uuid, Path)), request_body = SiteDraftBody,
    security(("session" = [])), responses(
    (status = 200, description = "The dates of the site after the save.", body = SiteVersions),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 409, description = "draft_conflict", body = ErrorBody),
    (status = 413, description = "document_too_large", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn save_site_draft(
    State(state): State<AppState>,
    member: TenantMember,
    ApiJson(body): ApiJson<SiteDraftBody>,
) -> AppResult<Json<SiteVersions>> {
    check_document(&body.draft)?;
    let txn = state.db.begin().await?;
    let site = locked_site(&txn, member.tenant.id).await?;
    if site.updated_at != body.updated_at {
        // A client repeats a save if it does not get the response. That is not a conflict.
        return if site.draft == body.draft {
            Ok(Json(site.into()))
        } else {
            Err(AppError::DraftConflict)
        };
    }
    let updated_at = after(Utc::now().fixed_offset(), site.updated_at);
    let mut active = site.into_active_model();
    active.draft = Set(body.draft);
    active.updated_at = Set(updated_at);
    // The response holds the stored values. The client sends `updated_at` back.
    let saved = active.update(&txn).await?;
    txn.commit().await?;
    Ok(Json(saved.into()))
}

#[derive(Deserialize, ToSchema)]
struct PublishBody {
    /// The `updated_at` of the draft that the member sees.
    updated_at: DateTime<FixedOffset>,
}

/// Publish the draft of the site. Guests then see it.
#[utoipa::path(post, path = "/{tenant_id}/site/publish", operation_id = "publishSite", tag = "sites",
    params(("tenant_id" = Uuid, Path)), request_body = PublishBody,
    security(("session" = [])), responses(
    (status = 200, description = "The dates of the site after the publish.", body = SiteVersions),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 409, description = "draft_conflict", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn publish_site(
    State(state): State<AppState>,
    member: TenantMember,
    ApiJson(body): ApiJson<PublishBody>,
) -> AppResult<Json<SiteVersions>> {
    let txn = state.db.begin().await?;
    let site = locked_site(&txn, member.tenant.id).await?;
    // Without this check, a member can publish an edit that the member did not see.
    if site.updated_at != body.updated_at {
        return Err(AppError::DraftConflict);
    }
    let now = Utc::now().fixed_offset();
    let published_at = site
        .published_at
        .map_or(now.trunc_subsecs(6), |old| after(now, old))
        .max(site.updated_at);
    let draft = site.draft.clone();
    let mut active = site.into_active_model();
    active.published = Set(Some(draft));
    active.published_at = Set(Some(published_at));
    let saved = active.update(&txn).await?;
    txn.commit().await?;
    Ok(Json(saved.into()))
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
    fn normalize_password_trims() {
        assert_eq!(normalize_password("  Sun flower ").unwrap(), "Sun flower");
    }

    #[test]
    fn normalize_password_accepts_limits() {
        for good in ["a", &"é".repeat(100)] {
            assert_eq!(normalize_password(good).unwrap(), good);
        }
    }

    #[test]
    fn normalize_password_rejects_bad_input() {
        for bad in ["", "   ", &"a".repeat(101), "a\u{0}b", "a\nb"] {
            assert!(
                matches!(normalize_password(bad), Err(AppError::InvalidInput)),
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

    /// A valid document with a compact JSON text of `len` bytes.
    fn document_of_len(len: usize) -> Value {
        let empty = json!({ "schemaVersion": 1, "text": "" });
        let overhead = serde_json::to_vec(&empty).unwrap().len();
        let document = json!({ "schemaVersion": 1, "text": "a".repeat(len - overhead) });
        assert_eq!(serde_json::to_vec(&document).unwrap().len(), len);
        document
    }

    #[test]
    fn accepts_the_default_document() {
        assert!(check_document(&default_document()).is_ok());
    }

    #[test]
    fn rejects_a_wrong_schema_version() {
        for bad in [
            json!({}),
            json!({ "schemaVersion": 2 }),
            json!({ "schemaVersion": "1" }),
            json!([]),
            json!(null),
        ] {
            assert!(
                matches!(check_document(&bad), Err(AppError::InvalidInput)),
                "{bad}"
            );
        }
    }

    #[test]
    fn accepts_the_size_limit() {
        assert!(check_document(&document_of_len(524_288)).is_ok());
        assert!(matches!(
            check_document(&document_of_len(524_289)),
            Err(AppError::DocumentTooLarge)
        ));
    }

    #[test]
    fn rejects_a_nul_character() {
        for bad in [
            json!({ "schemaVersion": 1, "pages": [{ "title": "a\u{0}b" }] }),
            json!({ "schemaVersion": 1, "pages": [{ "a\u{0}b": 1 }] }),
        ] {
            assert!(
                matches!(check_document(&bad), Err(AppError::InvalidInput)),
                "{bad}"
            );
        }
        // A backslash and letters are not a NUL character.
        let text = json!({ "schemaVersion": 1, "title": r"\u0000" });
        assert!(check_document(&text).is_ok());
    }

    #[test]
    fn a_new_version_is_later_than_the_old_version() {
        let old = DateTime::parse_from_rfc3339("2027-01-01T00:00:00.000005Z").unwrap();
        let earlier = DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z").unwrap();
        let later = DateTime::parse_from_rfc3339("2028-01-01T00:00:00Z").unwrap();
        // The clock moved back.
        assert_eq!(after(earlier, old), old + TimeDelta::microseconds(1));
        assert_eq!(after(later, old), later);
    }
}
