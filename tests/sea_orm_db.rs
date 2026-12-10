#![cfg(feature = "sea-orm")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use laravel_rust_query_builder::integrations::sea_orm::{
    ColumnMap, RelationFilterMap, RelationMap, apply_filters_and_sorts, apply_includes, apply_plan,
    apply_plan_with_relations, apply_relation_filters,
};
use laravel_rust_query_builder::{
    QueryBuilder, QueryBuilderError, RawQueryParams, RelationFilterMode, ResolvedPagination,
    ResolvedQueryPlan,
};
use sea_orm::sea_query::{BinOper, Expr, SelectStatement};
use sea_orm::{Database, QueryOrder, QuerySelect, QueryTrait, Schema, Select, entity::prelude::*};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "posts")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: i32,
    pub status: String,
    pub name: String,
    pub comments_count: Option<i64>,
    pub comments_exists: Option<bool>,
    pub deleted_at: Option<String>,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

/// The related entity. It lives in its own module because the SeaORM derive macro only
/// accepts a struct named `Model`.
pub mod comments {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "comments")]
    pub struct Model {
        #[sea_orm(primary_key)]
        pub id: i32,
        pub post_id: i32,
        pub body: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Builds the correlated subqueries of the `comments` relation.
struct Relations;

impl RelationMap for Relations {
    fn count_subquery(&self, relation: &str) -> Option<SelectStatement> {
        match relation {
            "comments" => Some(
                comments::Entity::find()
                    .select_only()
                    .column_as(
                        Expr::col(comments::Column::Id.as_column_ref()).count(),
                        "count",
                    )
                    .filter(comments_of_the_current_post())
                    .into_query(),
            ),
            _ => None,
        }
    }

    fn exists_subquery(&self, relation: &str) -> Option<SelectStatement> {
        match relation {
            "comments" => Some(
                comments::Entity::find()
                    .select_only()
                    .column(comments::Column::Id)
                    .filter(comments_of_the_current_post())
                    .into_query(),
            ),
            _ => None,
        }
    }
}

/// Builds the correlated subqueries of the relation-scoped filters.
struct RelationFilters;

impl RelationFilterMap for RelationFilters {
    fn relation_filter_subquery(
        &self,
        relation: &str,
        column: &str,
        mode: RelationFilterMode,
        values: &[String],
    ) -> Option<SelectStatement> {
        if relation != "comments" || column != "body" {
            return None;
        }
        let mut select = comments::Entity::find()
            .select_only()
            .column(comments::Column::Id)
            .filter(comments_of_the_current_post());
        for value in values {
            select = match mode {
                RelationFilterMode::Exact => select.filter(comments::Column::Body.eq(value)),
                RelationFilterMode::Partial => {
                    select.filter(comments::Column::Body.contains(value))
                }
                _ => return None,
            };
        }
        Some(select.into_query())
    }
}

/// The correlation between the comments of a post and the post of the outer query.
fn comments_of_the_current_post() -> sea_orm::Condition {
    sea_orm::Condition::any().add(
        Expr::col(comments::Column::PostId.as_column_ref())
            .binary(BinOper::Equal, Expr::col(Column::Id.as_column_ref())),
    )
}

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

    fn trashed_column(&self) -> Option<Column> {
        Some(Column::DeletedAt)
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
    db.execute(backend.build(&schema.create_table_from_entity(comments::Entity)))
        .await
        .unwrap();
    db.execute_unprepared(
        "INSERT INTO posts (id, status, name) VALUES
         (1, 'active', 'john'),
         (2, 'active', 'jane'),
         (3, 'inactive', 'bob'),
         (4, 'draft', '100% pure'),
         (5, 'draft', '100x pure')",
    )
    .await
    .unwrap();
    db.execute_unprepared(
        "INSERT INTO comments (id, post_id, body) VALUES
         (1, 1, 'first'),
         (2, 1, 'second'),
         (3, 2, 'third')",
    )
    .await
    .unwrap();
    // #43: a deleted row, for the soft-delete filter.
    db.execute_unprepared(
        "INSERT INTO posts (id, status, name, deleted_at) VALUES
         (6, 'archived', 'ghost', '2026-12-10 00:00:00')",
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

    // #35: a relation-scoped filter keeps the root rows that have a matching related row.
    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_relation_filter("comments.body")
        .resolve_str("filter[comments.body]=first")
        .unwrap();
    let rows = apply_relation_filters(Entity::find(), &plan, &RelationFilters)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![1]);

    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_relation_filter("comments.body")
        .allow_partial_filter("comments.body")
        .resolve_str("filter[comments.body]=ir")
        .unwrap();
    let rows = apply_relation_filters(Entity::find(), &plan, &RelationFilters)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let mut ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 2]);

    // #43: the soft-delete filter selects the deleted rows, the ones that are not, or both.
    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_trashed_filter("trashed")
        .resolve_str("filter[trashed]=only")
        .unwrap();
    let rows = apply_filters_and_sorts(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![6]);

    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_trashed_filter("trashed")
        .resolve_str("filter[trashed]=without")
        .unwrap();
    let rows = apply_filters_and_sorts(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let mut ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 2, 3, 4, 5]);

    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_trashed_filter("trashed")
        .resolve_str("filter[trashed]=with")
        .unwrap();
    let rows = apply_filters_and_sorts(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let mut ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 2, 3, 4, 5, 6]);

    // #35 review: the combined function applies the root filters and the relation filters.
    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_filter("status")
        .allow_relation_filter("comments.body")
        .resolve_str("filter[status]=active&filter[comments.body]=first")
        .unwrap();
    let rows = apply_plan_with_relations(Entity::find(), &plan, &Map, &RelationFilters)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![1]);

    // The root adapter rejects the plan instead of running it without the relation filter.
    let err = apply_plan(Entity::find(), &plan, &Map).err().unwrap();
    assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));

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

    // #24: a partial filter ignores the case and escapes the LIKE metacharacters.
    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_partial_filter("name")
        .resolve_str("filter[name]=JO")
        .unwrap();
    let rows = apply_filters_and_sorts(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![1]);

    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_partial_filter("name")
        .resolve_str("filter[name]=100%25")
        .unwrap();
    let rows = apply_filters_and_sorts(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![4]);

    // #27: the anchored patterns do not match in the middle.
    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_begins_with_filter("name")
        .resolve_str("filter[name]=joh")
        .unwrap();
    let rows = apply_filters_and_sorts(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![1]);

    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_ends_with_filter("name")
        .resolve_str("filter[name]=ohn")
        .unwrap();
    let rows = apply_filters_and_sorts(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![1]);

    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_begins_with_filter("name")
        .resolve_str("filter[name]=ohn")
        .unwrap();
    let rows = apply_filters_and_sorts(Entity::find(), &plan, &Map)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let ids: Vec<i32> = rows.into_iter().map(|r| r.id).collect();
    assert!(ids.is_empty());

    // #26: the count and the exists include are projected next to the root row.
    let plan = QueryBuilder::<Select<Entity>>::new()
        .allow_count_include("comments")
        .allow_exists_include("comments")
        .resolve_str("include=commentsCount,commentsExists")
        .unwrap();
    let rows = apply_includes(Entity::find().order_by_asc(Column::Id), &plan, &Relations)
        .unwrap()
        .all(db)
        .await
        .unwrap();
    let counts: Vec<Option<i64>> = rows.iter().map(|row| row.comments_count).collect();
    let exists: Vec<Option<bool>> = rows.iter().map(|row| row.comments_exists).collect();
    assert_eq!(
        counts,
        [Some(2), Some(1), Some(0), Some(0), Some(0), Some(0)]
    );
    assert_eq!(
        exists,
        [
            Some(true),
            Some(true),
            Some(false),
            Some(false),
            Some(false),
            Some(false)
        ]
    );

    // Regression: a plan built outside the builder must never panic when it reaches the database.
    let out_of_range = ResolvedQueryPlan {
        filters: Vec::new(),
        groups: Vec::new(),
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
    db.execute_unprepared("DROP TABLE IF EXISTS comments")
        .await
        .unwrap();
    run_real_db(&db).await;
}
