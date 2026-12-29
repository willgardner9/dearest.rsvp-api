use std::ops::RangeInclusive;

use axum::{Json, extract::State, http::StatusCode};
use chrono::{Datelike, NaiveDate, Utc};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set, TransactionTrait,
};
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    AppState,
    auth::{
        extract::{TenantMember, VerifiedUser},
        validate::validate_text,
    },
    dto::{Member, Tenant},
    entities::{tenants, user_tenant_memberships, users},
    error::{AppError, AppResult, ErrorBody},
    json::ApiJson,
};

const MAX_TENANT_NAME_LEN: usize = 200;
const WEDDING_YEARS: RangeInclusive<i32> = 2000..=2100;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(create_tenant))
        .routes(routes!(get_tenant, update_tenant))
        .routes(routes!(list_members))
}

#[derive(Deserialize, ToSchema)]
struct CreateTenantBody {
    name: String,
}

#[derive(Deserialize, ToSchema)]
struct UpdateTenantBody {
    name: String,
    // Serde reads an `Option` field that is not in the body as `None`. That would remove
    // the date. `deserialize_with` makes a missing field an error.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    wedding_date: Option<NaiveDate>,
}

#[utoipa::path(post, path = "/", operation_id = "createTenant", tag = "tenants", request_body = CreateTenantBody,
    security(("session" = [])), responses(
    (status = 201, description = "Tenant made.", body = Tenant),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn create_tenant(
    State(state): State<AppState>,
    VerifiedUser(session): VerifiedUser,
    ApiJson(body): ApiJson<CreateTenantBody>,
) -> AppResult<(StatusCode, Json<Tenant>)> {
    let name = validate_text(&body.name, MAX_TENANT_NAME_LEN)?;
    let now = Utc::now().fixed_offset();
    let txn = state.db.begin().await?;
    let tenant = tenants::ActiveModel {
        id: Set(Uuid::now_v7()),
        name: Set(name),
        created_at: Set(now),
        updated_at: Set(now),
        wedding_date: Set(None),
    }
    .insert(&txn)
    .await?;
    user_tenant_memberships::ActiveModel {
        user_id: Set(session.user.id),
        tenant_id: Set(tenant.id),
        created_at: Set(now),
    }
    .insert(&txn)
    .await?;
    txn.commit().await?;
    Ok((StatusCode::CREATED, Json(tenant.into())))
}

// `TenantMember` gives 404 for a bad ID, a missing tenant, and a tenant of someone else.
#[utoipa::path(get, path = "/{tenant_id}", operation_id = "getTenant", tag = "tenants", params(("tenant_id" = Uuid, Path)),
    security(("session" = [])), responses(
    (status = 200, description = "The tenant.", body = Tenant),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn get_tenant(member: TenantMember) -> Json<Tenant> {
    Json(member.tenant.into())
}

#[utoipa::path(put, path = "/{tenant_id}", operation_id = "updateTenant", tag = "tenants", params(("tenant_id" = Uuid, Path)),
    request_body = UpdateTenantBody, security(("session" = [])), responses(
    (status = 200, description = "The tenant with the new name and date.", body = Tenant),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn update_tenant(
    State(state): State<AppState>,
    member: TenantMember,
    ApiJson(body): ApiJson<UpdateTenantBody>,
) -> AppResult<Json<Tenant>> {
    let name = validate_text(&body.name, MAX_TENANT_NAME_LEN)?;
    if body
        .wedding_date
        .is_some_and(|date| !WEDDING_YEARS.contains(&date.year()))
    {
        return Err(AppError::InvalidInput);
    }
    let mut tenant: tenants::ActiveModel = member.tenant.into();
    tenant.name = Set(name);
    tenant.wedding_date = Set(body.wedding_date);
    tenant.updated_at = Set(Utc::now().fixed_offset());
    Ok(Json(tenant.update(&state.db).await?.into()))
}

#[utoipa::path(get, path = "/{tenant_id}/members", operation_id = "listMembers", tag = "tenants", params(("tenant_id" = Uuid, Path)),
    security(("session" = [])), responses(
    (status = 200, description = "The members of the tenant.", body = Vec<Member>),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn list_members(
    State(state): State<AppState>,
    member: TenantMember,
) -> AppResult<Json<Vec<Member>>> {
    let rows = user_tenant_memberships::Entity::find()
        .filter(user_tenant_memberships::Column::TenantId.eq(member.tenant.id))
        .order_by_asc(user_tenant_memberships::Column::CreatedAt)
        .find_also_related(users::Entity)
        .all(&state.db)
        .await?;
    let members: Vec<Member> = rows
        .into_iter()
        .filter_map(|(_, user)| user)
        .map(|user| Member {
            user_id: user.id,
            name: user.name,
            email: user.email,
        })
        .collect();
    Ok(Json(members))
}
