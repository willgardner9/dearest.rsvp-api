use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // A reply belongs to an invite. To remove the invite deletes the reply.
        manager
            .get_connection()
            .execute_unprepared(
                r#"
CREATE TABLE rsvps (
    event_id uuid NOT NULL,
    guest_id uuid NOT NULL,
    attending boolean NOT NULL,
    updated_at timestamptz NOT NULL,
    PRIMARY KEY (event_id, guest_id),
    FOREIGN KEY (event_id, guest_id) REFERENCES event_invites (event_id, guest_id) ON DELETE CASCADE
);
CREATE INDEX rsvps_guest_id_idx ON rsvps (guest_id);
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE rsvps;")
            .await?;
        Ok(())
    }
}
