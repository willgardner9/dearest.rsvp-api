use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // An answer belongs to a reply and to a question. If you delete one of them, the
        // database also deletes the answer. The options of a `choice` question are in one
        // JSON value.
        manager
            .get_connection()
            .execute_unprepared(
                r#"
CREATE TABLE event_questions (
    id uuid PRIMARY KEY,
    event_id uuid NOT NULL REFERENCES wedding_events (id) ON DELETE CASCADE,
    position integer NOT NULL,
    kind text NOT NULL CHECK (kind IN ('text', 'choice')),
    label text NOT NULL,
    required boolean NOT NULL,
    options jsonb NOT NULL
);
CREATE INDEX event_questions_event_id_idx ON event_questions (event_id);
CREATE TABLE rsvp_answers (
    event_id uuid NOT NULL,
    guest_id uuid NOT NULL,
    question_id uuid NOT NULL REFERENCES event_questions (id) ON DELETE CASCADE,
    value text NOT NULL,
    PRIMARY KEY (event_id, guest_id, question_id),
    FOREIGN KEY (event_id, guest_id) REFERENCES rsvps (event_id, guest_id) ON DELETE CASCADE
);
CREATE INDEX rsvp_answers_question_id_idx ON rsvp_answers (question_id);
CREATE INDEX rsvp_answers_guest_id_idx ON rsvp_answers (guest_id);
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE rsvp_answers; DROP TABLE event_questions;")
            .await?;
        Ok(())
    }
}
