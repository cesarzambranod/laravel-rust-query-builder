#![cfg(feature = "sea-orm")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use laravel_rust_query_builder::integrations::sea_orm::{
    ColumnMap, apply_filters_and_sorts, apply_plan,
};
use laravel_rust_query_builder::{
    QueryBuilder, QueryBuilderError, RawQueryParams, ResolvedPagination, ResolvedQueryPlan,
};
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

struct EmptyMap;
impl ColumnMap for EmptyMap {
    type Entity = Entity;
    fn column(&self, _name: &str) -> Option<Column> {
        None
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

    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_sort("id")
        .allow_pagination()
        .resolve_str("sort=id&page[number]=2&page[size]=1")
        .unwrap();
    let rows = apply_plan(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![2]);

    // Regression: a plan built outside the builder must never panic when it reaches the database.
    let out_of_range = ResolvedQueryPlan {
        filters: Vec::new(),
        sorts: Vec::new(),
        includes: Vec::new(),
        fields: std::collections::BTreeMap::new(),
        pagination: Some(ResolvedPagination {
            page: usize::MAX,
            per_page: usize::MAX,
        }),
    };
    let rows = apply_plan(Entity::find(), &out_of_range, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    assert!(rows.is_empty());

    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_filter("status")
        .resolve_str("filter[status]=active")
        .unwrap();
    let err = apply_filters_and_sorts(Entity::find(), &plan, &EmptyMap).unwrap_err();
    assert!(matches!(
        err,
        QueryBuilderError::UnmappedColumn {
            column,
            operation,
        } if column == "status" && operation == "filter"
    ));
}

#[test]
fn pagination_beyond_the_representable_range_is_rejected() {
    let err = QueryBuilder::<Select<Entity>>::new()
        .allow_pagination()
        .resolve_str("page[number]=9223372036854775807&page[size]=2")
        .err()
        .unwrap();
    assert!(matches!(
        err,
        QueryBuilderError::InvalidPaginationValue { parameter, .. } if parameter == "page[number]"
    ));
}

#[test]
fn plan_keeps_relation_includes_and_fields_entity_specific() {
    let raw = RawQueryParams::parse(
        "include=author,author.posts&fields=id,name&fields[author]=id,name&fields[author.posts]=id,title",
    )
    .unwrap();
    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_include("author")
        .allow_include("author.posts")
        .allow_root_fields(["id", "name"])
        .allow_fields("author", ["id", "name"])
        .allow_fields("author.posts", ["id", "title"])
        .resolve(&raw)
        .unwrap();

    assert_eq!(plan.includes_root()[0].segments(), ["author"]);
    assert_eq!(plan.includes_by_depth(2)[0].segments(), ["author", "posts"]);
    assert_eq!(
        plan.root_fields().unwrap(),
        &["id".to_string(), "name".to_string()]
    );
    assert_eq!(
        plan.fields_for_resource("author").unwrap(),
        &["id".to_string(), "name".to_string()]
    );
    assert_eq!(
        plan.fields_for_resource("author.posts").unwrap(),
        &["id".to_string(), "title".to_string()]
    );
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
