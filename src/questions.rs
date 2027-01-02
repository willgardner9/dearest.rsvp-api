//! The questions of an event. A member saves all of them in one request, and the save
//! goes live at once.
//!
//! Do not write a question, an option or an answer to a log.

use std::collections::{HashMap, HashSet};

use axum::{
    Json,
    extract::{Path, State},
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, IntoActiveModel, QueryFilter,
    QueryOrder, TransactionTrait,
};
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use uuid::Uuid;

use crate::{
    AppState,
    auth::extract::TenantMember,
    dto::{EventQuestion, QuestionOption, WeddingEvent},
    entities::{
        event_questions::{self, QuestionKind, QuestionOptions},
        rsvp_answers,
    },
    error::{AppError, AppResult, ErrorBody},
    events::{check_text, guest_ids, lock_event},
    json::ApiJson,
};

const MAX_QUESTIONS: usize = 20;
const MAX_LABEL_LEN: usize = 200;
const OPTIONS: std::ops::RangeInclusive<usize> = 2..=20;
const MAX_OPTION_LEN: usize = 100;

pub fn tenant_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(save_questions))
}

#[derive(Deserialize, ToSchema)]
struct QuestionsBody {
    /// All questions of the event, in order. The API deletes a question that is not here.
    questions: Vec<QuestionInput>,
}

#[derive(Deserialize, ToSchema)]
struct QuestionInput {
    /// The ID of a question of this event, or null for a new question.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    id: Option<Uuid>,
    /// The type cannot change after the first save.
    kind: QuestionKind,
    label: String,
    required: bool,
    /// 2 to 20 options for `choice`, and none for `text`.
    options: Vec<OptionInput>,
}

#[derive(Deserialize, ToSchema)]
struct OptionInput {
    /// The ID of an option of this question, or null for a new option.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    id: Option<Uuid>,
    label: String,
}

impl QuestionInput {
    /// Trim the labels and check the question on its own.
    fn check(mut self) -> AppResult<Self> {
        self.label = check_text(&self.label, MAX_LABEL_LEN)?;
        let count_is_good = match self.kind {
            QuestionKind::Text => self.options.is_empty(),
            QuestionKind::Choice => OPTIONS.contains(&self.options.len()),
        };
        if !count_is_good {
            return Err(AppError::InvalidInput);
        }
        let mut labels = HashSet::new();
        for option in &mut self.options {
            option.label = check_text(&option.label, MAX_OPTION_LEN)?;
            // A guest cannot see a difference in capital letters only.
            if !labels.insert(option.label.to_lowercase()) {
                return Err(AppError::InvalidInput);
            }
        }
        Ok(self)
    }
}

/// The questions of some events, in order. An event without a question is not in the map.
pub async fn of_events(
    db: &impl ConnectionTrait,
    event_ids: &[Uuid],
) -> AppResult<HashMap<Uuid, Vec<EventQuestion>>> {
    let rows = event_questions::Entity::find()
        .filter(event_questions::Column::EventId.is_in(event_ids.iter().copied()))
        .order_by_asc(event_questions::Column::Position)
        .all(db)
        .await?;
    let mut by_event: HashMap<Uuid, Vec<EventQuestion>> = HashMap::new();
    for row in rows {
        by_event.entry(row.event_id).or_default().push(row.into());
    }
    Ok(by_event)
}

/// The questions of one event, in order.
pub(crate) async fn of_event(
    db: &impl ConnectionTrait,
    event_id: Uuid,
) -> AppResult<Vec<EventQuestion>> {
    Ok(of_events(db, &[event_id])
        .await?
        .remove(&event_id)
        .unwrap_or_default())
}

/// Replace the questions of an event. A question and an option with an ID keep that ID.
async fn save(
    db: &impl ConnectionTrait,
    event_id: Uuid,
    questions: Vec<QuestionInput>,
) -> AppResult<()> {
    let mut old: HashMap<Uuid, event_questions::Model> = event_questions::Entity::find()
        .filter(event_questions::Column::EventId.eq(event_id))
        .all(db)
        .await?
        .into_iter()
        .map(|row| (row.id, row))
        .collect();

    // Check all IDs before the first write.
    let mut kept = Vec::new();
    let mut new = Vec::new();
    let mut removed_options = Vec::new();
    for (position, question) in questions.into_iter().enumerate() {
        // `remove` also stops the second use of an ID.
        let before = question
            .id
            .map(|id| old.remove(&id).ok_or(AppError::InvalidInput))
            .transpose()?;
        if before.as_ref().is_some_and(|row| row.kind != question.kind) {
            return Err(AppError::InvalidInput);
        }
        let mut old_options: HashSet<Uuid> = before
            .iter()
            .flat_map(|row| row.options.0.iter().map(|option| option.id))
            .collect();
        let options = question
            .options
            .into_iter()
            .map(|option| {
                let id = match option.id {
                    None => Uuid::now_v7(),
                    Some(id) if old_options.remove(&id) => id,
                    Some(_) => return Err(AppError::InvalidInput),
                };
                Ok(QuestionOption {
                    id,
                    label: option.label,
                })
            })
            .collect::<AppResult<Vec<_>>>()?;
        let row = event_questions::Model {
            id: before.as_ref().map_or_else(Uuid::now_v7, |row| row.id),
            event_id,
            // An event has 20 questions or fewer.
            position: position as i32,
            kind: question.kind,
            label: question.label,
            required: question.required,
            options: QuestionOptions(options),
        };
        if before.is_some() {
            if !old_options.is_empty() {
                removed_options.push((row.id, old_options));
            }
            kept.push(row);
        } else {
            new.push(row);
        }
    }

    // The database deletes the answers of a deleted question.
    if !old.is_empty() {
        event_questions::Entity::delete_many()
            .filter(event_questions::Column::Id.is_in(old.into_keys()))
            .exec(db)
            .await?;
    }
    for (question_id, option_ids) in removed_options {
        let values = option_ids.into_iter().map(|id| id.to_string());
        rsvp_answers::Entity::delete_many()
            .filter(rsvp_answers::Column::QuestionId.eq(question_id))
            .filter(rsvp_answers::Column::Value.is_in(values))
            .exec(db)
            .await?;
    }
    for row in kept {
        row.into_active_model().reset_all().update(db).await?;
    }
    for row in new {
        row.into_active_model().insert(db).await?;
    }
    Ok(())
}

#[utoipa::path(put, path = "/{tenant_id}/events/{event_id}/questions", operation_id = "saveEventQuestions", tag = "events",
    params(("tenant_id" = Uuid, Path), ("event_id" = Uuid, Path)), request_body = QuestionsBody,
    security(("session" = [])), responses(
    (status = 200, description = "The event with its questions.", body = WeddingEvent),
    (status = 400, description = "invalid_input", body = ErrorBody),
    (status = 401, description = "unauthenticated", body = ErrorBody),
    (status = 403, description = "forbidden_origin, email_not_verified", body = ErrorBody),
    (status = 404, description = "not_found", body = ErrorBody),
    (status = 500, description = "internal", body = ErrorBody),
))]
async fn save_questions(
    State(state): State<AppState>,
    member: TenantMember,
    Path((_, event_id)): Path<(String, String)>,
    ApiJson(body): ApiJson<QuestionsBody>,
) -> AppResult<Json<WeddingEvent>> {
    if body.questions.len() > MAX_QUESTIONS {
        return Err(AppError::InvalidInput);
    }
    let questions = body
        .questions
        .into_iter()
        .map(QuestionInput::check)
        .collect::<AppResult<Vec<_>>>()?;
    let txn = state.db.begin().await?;
    // A reply save holds a share lock on the event, so this lock waits for it.
    let event = lock_event(&txn, member.tenant.id, &event_id).await?;
    save(&txn, event.id, questions).await?;
    let ids = guest_ids(&txn, event.id).await?;
    let questions = of_event(&txn, event.id).await?;
    txn.commit().await?;
    Ok(Json(WeddingEvent::new(event, ids, questions)))
}
