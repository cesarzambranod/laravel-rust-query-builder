#![cfg(feature = "sea-orm")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use laravel_rust_query_builder::integrations::sea_orm::{ColumnMap, apply_filters_and_sorts};
use laravel_rust_query_builder::{QueryBuilder, RawQueryParams};
use sea_orm::{Database, Schema, Select, entity::prelude::*};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "posts")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    pub status: String,
    pub name: String,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

struct Map;
impl ColumnMap for Map {
    type Entity = Entity;
    fn column(&self, name: &str) -> Option<Column> {
        match name {
            "status" => Some(Column::Status),
            "name" => Some(Column::Name),
            "id" => Some(Column::Id),
            _ => None,
        }
    }
}

async fn run_real_db(db: &sea_orm::DatabaseConnection) {
    let backend = db.get_database_backend();
    let schema = Schema::new(backend);
    db.execute(backend.build(&schema.create_table_from_entity(Entity)))
        .await
        .unwrap();
    db.execute_unprepared(
        "INSERT INTO posts (id, status, name) VALUES
         (1, 'active', 'john'),
         (2, 'active', 'jane'),
         (3, 'inactive', 'bob')",
    )
    .await
    .unwrap();

    let raw = RawQueryParams::parse("filter[status]=active&filter[name]=jo&sort=-id").unwrap();
    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_filter("status")
        .allow_partial_filter("name")
        .allow_sort("id")
        .resolve(&raw)
        .unwrap();

    let rows = apply_filters_and_sorts(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![1]);

    let raw = RawQueryParams::parse("filter[status]=active,inactive&sort=-id").unwrap();
    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_filter("status")
        .allow_sort("id")
        .resolve(&raw)
        .unwrap();
    let rows = apply_filters_and_sorts(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![3, 2, 1]);
}

#[tokio::test]
async fn executes_against_sqlite() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    run_real_db(&db).await;
}

#[tokio::test]
async fn executes_against_postgres() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("skipping postgres test: DATABASE_URL not set");
        return;
    };
    let db = Database::connect(&url).await.unwrap();
    db.execute_unprepared("DROP TABLE IF EXISTS posts")
        .await
        .unwrap();
    run_real_db(&db).await;
}
