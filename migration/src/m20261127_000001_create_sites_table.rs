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
CREATE TABLE sites (
    tenant_id uuid PRIMARY KEY REFERENCES tenants (id) ON DELETE CASCADE,
    slug text NOT NULL UNIQUE,
    draft jsonb NOT NULL,
    published jsonb,
    security_level text NOT NULL DEFAULT 'open'
        CHECK (security_level IN ('open', 'password', 'pin')),
    password text,
    updated_at timestamptz NOT NULL DEFAULT now(),
    published_at timestamptz
);
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("DROP TABLE sites;")
            .await?;
        Ok(())
    }
}
