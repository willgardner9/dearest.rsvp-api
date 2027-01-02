use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // The default fills the old rows. A new row must give its time zone.
        manager
            .get_connection()
            .execute_unprepared(
                "ALTER TABLE wedding_events ADD COLUMN time_zone text NOT NULL DEFAULT 'UTC'; \
                 ALTER TABLE wedding_events ALTER COLUMN time_zone DROP DEFAULT;",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("ALTER TABLE wedding_events DROP COLUMN time_zone;")
            .await?;
        Ok(())
    }
}
