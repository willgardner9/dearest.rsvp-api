use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // A plus one is a guest that points to its host. Only a plus one can have no name.
        manager
            .get_connection()
            .execute_unprepared(
                r#"
ALTER TABLE parties ADD COLUMN name text, ADD COLUMN tags text[] NOT NULL DEFAULT '{}';
ALTER TABLE guests
    ADD COLUMN tags text[] NOT NULL DEFAULT '{}',
    ADD COLUMN plus_one_of_guest_id uuid REFERENCES guests (id) ON DELETE CASCADE,
    ALTER COLUMN name DROP NOT NULL,
    ADD CONSTRAINT guests_name_check
        CHECK (name IS NOT NULL OR plus_one_of_guest_id IS NOT NULL);
CREATE INDEX guests_plus_one_of_guest_id_idx ON guests (plus_one_of_guest_id);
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
DELETE FROM guests WHERE name IS NULL;
DROP INDEX guests_plus_one_of_guest_id_idx;
ALTER TABLE guests
    DROP CONSTRAINT guests_name_check,
    DROP COLUMN plus_one_of_guest_id,
    DROP COLUMN tags,
    ALTER COLUMN name SET NOT NULL;
ALTER TABLE parties DROP COLUMN name, DROP COLUMN tags;
"#,
            )
            .await?;
        Ok(())
    }
}
