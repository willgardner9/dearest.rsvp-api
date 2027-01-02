pub use sea_orm_migration::prelude::*;

mod m20261114_000001_create_auth_tables;
mod m20261127_000001_create_sites_table;
mod m20261229_000001_add_wedding_date;
mod m20261229_000002_create_guest_tables;
mod m20270101_000001_add_guest_invite_links;
mod m20270101_000002_add_party_names_and_plus_ones;
mod m20270101_000003_create_event_tables;
mod m20270102_000001_add_event_time_zone;
mod m20270102_000002_create_rsvps_table;
mod m20270103_000001_create_question_tables;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261114_000001_create_auth_tables::Migration),
            Box::new(m20261127_000001_create_sites_table::Migration),
            Box::new(m20261229_000001_add_wedding_date::Migration),
            Box::new(m20261229_000002_create_guest_tables::Migration),
            Box::new(m20270101_000001_add_guest_invite_links::Migration),
            Box::new(m20270101_000002_add_party_names_and_plus_ones::Migration),
            Box::new(m20270101_000003_create_event_tables::Migration),
            Box::new(m20270102_000001_add_event_time_zone::Migration),
            Box::new(m20270102_000002_create_rsvps_table::Migration),
            Box::new(m20270103_000001_create_question_tables::Migration),
        ]
    }
}
