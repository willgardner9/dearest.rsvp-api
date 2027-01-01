use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // No client could set the level `pin`. A `pin` row stays closed as `password`.
        manager
            .get_connection()
            .execute_unprepared(
                r#"
ALTER TABLE parties ADD COLUMN invite_token text;
UPDATE parties SET invite_token = substr(replace(gen_random_uuid()::text, '-', ''), 1, 16);
ALTER TABLE parties ALTER COLUMN invite_token SET NOT NULL;
ALTER TABLE parties ADD CONSTRAINT parties_invite_token_key UNIQUE (invite_token);
UPDATE sites SET security_level = 'password' WHERE security_level = 'pin';
ALTER TABLE sites DROP CONSTRAINT sites_security_level_check;
ALTER TABLE sites ADD CONSTRAINT sites_security_level_check
    CHECK (security_level IN ('open', 'password'));
"#,
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(
                r#"
ALTER TABLE sites DROP CONSTRAINT sites_security_level_check;
ALTER TABLE sites ADD CONSTRAINT sites_security_level_check
    CHECK (security_level IN ('open', 'password', 'pin'));
ALTER TABLE parties DROP COLUMN invite_token;
"#,
            )
            .await?;
        Ok(())
    }
}
