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
CREATE TABLE parties (
    id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES tenants (id) ON DELETE CASCADE,
    address text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX parties_tenant_id_idx ON parties (tenant_id);
CREATE TABLE guests (
    id uuid PRIMARY KEY,
    party_id uuid NOT NULL REFERENCES parties (id) ON DELETE CASCADE,
    position integer NOT NULL,
    name text NOT NULL,
    email text,
    phone text
);
CREATE INDEX guests_party_id_idx ON guests (party_id);
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE guests; DROP TABLE parties;")
            .await?;
        Ok(())
    }
}
