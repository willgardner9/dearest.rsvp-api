//! `SeaORM` Entity for the `event_questions` table. An event has zero or more questions.

use sea_orm::{FromJsonQueryResult, entity::prelude::*};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::dto::QuestionOption;

/// How a guest answers a question: with a text, or with one of the options.
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, EnumIter, DeriveActiveEnum, Serialize, Deserialize, ToSchema,
)]
#[sea_orm(rs_type = "String", db_type = "Text")]
#[serde(rename_all = "lowercase")]
pub enum QuestionKind {
    #[sea_orm(string_value = "text")]
    Text,
    #[sea_orm(string_value = "choice")]
    Choice,
}

/// The options of a question, in order. A `text` question has none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, FromJsonQueryResult)]
pub struct QuestionOptions(pub Vec<QuestionOption>);

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "event_questions")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub event_id: Uuid,
    /// The place of the question in the list of the event, from 0.
    pub position: i32,
    #[sea_orm(column_type = "Text")]
    pub kind: QuestionKind,
    #[sea_orm(column_type = "Text")]
    pub label: String,
    pub required: bool,
    #[sea_orm(column_type = "JsonBinary")]
    pub options: QuestionOptions,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
