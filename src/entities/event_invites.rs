//! `SeaORM` Entity for the `event_invites` table. One row invites one guest to one event.

use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
#[sea_orm(table_name = "event_invites")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub event_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub guest_id: Uuid,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::wedding_events::Entity",
        from = "Column::EventId",
        to = "super::wedding_events::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    WeddingEvents,
    #[sea_orm(
        belongs_to = "super::guests::Entity",
        from = "Column::GuestId",
        to = "super::guests::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    Guests,
}

impl Related<super::wedding_events::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::WeddingEvents.def()
    }
}

impl Related<super::guests::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Guests.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
