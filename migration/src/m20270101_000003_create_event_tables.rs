use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
CREATE TABLE wedding_events (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    name text NOT NULL,
    date date,
    start_time time,
    place text,
    note text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX wedding_events_tenant_id_idx ON wedding_events (tenant_id);
CREATE TABLE event_invites (
    event_id uuid NOT NULL REFERENCES wedding_events (id) ON DELETE CASCADE,
    guest_id uuid NOT NULL REFERENCES guests (id) ON DELETE CASCADE,
    PRIMARY KEY (event_id, guest_id)
);
CREATE INDEX event_invites_guest_id_idx ON event_invites (guest_id);
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE event_invites; DROP TABLE wedding_events;")
            .await?;
        Ok(())
    }
}
