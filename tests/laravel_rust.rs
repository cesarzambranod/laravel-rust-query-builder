#![cfg(feature = "laravel-rust")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::cell::RefCell;

use laravel::db::{Builder, Expr, col};
use laravel::http::Request;
use laravel::model::{HasMany, Relation, model};
use laravel_rust_query_builder::integrations::laravel_rust::{
    ColumnMap, RelationMap, apply_filters_and_sorts, apply_includes, apply_pagination,
    apply_relation_filters, resolve_request,
};
use laravel_rust_query_builder::{
    Aggregate, FilterGroup, FilterMatchMode, FilterOperator, IncludePath, QueryBuilder,
    QueryBuilderError, RelationFilterMode, ResolvedPagination, ResolvedQueryPlan, ScopeHandler,
};

#[model]
pub struct User {
    pub id: i64,
    pub status: String,
    #[has_many]
    pub posts: HasMany<Post>,
}

#[model]
pub struct Post {
    pub id: i64,
    pub user_id: i64,
    #[has_many]
    pub comments: HasMany<Comment>,
}

#[model]
pub struct Comment {
    pub id: i64,
    pub post_id: i64,
}

fn request(uri: &str) -> Request {
    Request::from_http(
        axum::http::Request::builder()
            .uri(uri)
            .body(axum::body::Body::empty())
            .unwrap(),
    )
}

#[test]
fn resolves_raw_query_from_request_and_preserves_fields_in_the_plan() {
    let builder = QueryBuilder::<Builder<User>>::new()
        .allow_filter("status")
        .allow_sort("id")
        .allow_include("posts")
        .allow_root_fields(["id"]);
    let request = request("/users?filter%5Bstatus%5D=active&sort=-id&include=posts&fields=id");

    let plan = resolve_request(&builder, &request).unwrap();

    assert_eq!(plan.filters[0].field, "status");
    assert_eq!(plan.sorts[0].field, "id");
    assert_eq!(plan.includes[0].segments(), ["posts"]);
    assert_eq!(plan.root_fields().unwrap(), &["id".to_string()]);
}

#[test]
fn absent_query_resolves_to_an_empty_plan() {
    let builder = QueryBuilder::<Builder<User>>::new();

    let plan = resolve_request(&builder, &request("/users")).unwrap();

    assert!(plan.filters.is_empty());
    assert!(plan.sorts.is_empty());
    assert!(plan.includes.is_empty());
    assert!(plan.fields.is_empty());
}

#[test]
fn malformed_request_query_is_rejected_by_the_core_parser() {
    let builder = QueryBuilder::<Builder<User>>::new();

    let error = resolve_request(&builder, &request("/users?filter%5B%5D=x"))
        .err()
        .unwrap();

    assert!(matches!(error, QueryBuilderError::MalformedQuery(_)));
}

struct UserColumns;

impl ColumnMap<User> for UserColumns {
    fn column(&self, name: &str) -> Option<Expr> {
        match name {
            "id" => Some(col("id")),
            "status" => Some(col("status")),
            _ => None,
        }
    }

    fn trashed_column(&self) -> Option<Expr> {
        Some(col("deleted_at"))
    }
}

#[test]
fn applies_filters_and_sorts_only_through_explicit_column_mapping() {
    let builder = QueryBuilder::<Builder<User>>::new()
        .allow_filter("status")
        .allow_sort("id");
    let plan = builder
        .resolve_str("filter[status]=active&sort=-id")
        .unwrap();

    let query = apply_filters_and_sorts(User::query(), &plan, &UserColumns).unwrap();
    let debug = format!("{query:?}");

    assert!(debug.contains("status"));
    assert!(debug.contains("active"));
    assert!(debug.contains("id"));
}

#[test]
fn the_conjunction_of_a_group_decides_how_its_members_are_combined() {
    let or_builder = QueryBuilder::<Builder<User>>::new()
        .allow_filter("status")
        .allow_filter("id")
        .allow_filter_group("q", FilterGroup::or(["status", "id"]));
    let or_plan = or_builder.resolve_str("filter[q]=John").unwrap();
    let or_debug = format!(
        "{:?}",
        apply_filters_and_sorts(User::query(), &or_plan, &UserColumns).unwrap()
    );

    let and_builder = QueryBuilder::<Builder<User>>::new()
        .allow_filter("status")
        .allow_filter("id")
        .allow_filter_group("q", FilterGroup::and(["status", "id"]));
    let and_plan = and_builder.resolve_str("filter[q]=John").unwrap();
    let and_debug = format!(
        "{:?}",
        apply_filters_and_sorts(User::query(), &and_plan, &UserColumns).unwrap()
    );

    // The OR group is an `any` of its members and the AND group is an `all` of them.
    assert!(or_debug.contains("Condition(Any("), "or group: {or_debug}");
    assert!(!or_debug.contains("Condition(All("), "or group: {or_debug}");
    assert!(
        and_debug.contains("Condition(All("),
        "and group: {and_debug}"
    );
}

// #42
#[test]
fn a_scope_filter_is_applied_by_the_adapter() {
    struct Popular;
    impl ScopeHandler<Builder<User>> for Popular {
        fn apply(
            &self,
            ctx: &mut Builder<User>,
            field: &str,
            values: &[String],
            mode: FilterMatchMode,
        ) -> Result<(), QueryBuilderError> {
            let column = match field {
                "popular" => col("status"),
                _ => return Err(QueryBuilderError::DisallowedFilter(field.into())),
            };
            let value = values.first().cloned().unwrap_or_default();
            let condition = match mode {
                FilterMatchMode::Exact => column.eq(value.as_str()),
                FilterMatchMode::Partial => column.contains(value.as_str()),
                _ => column.eq(value.as_str()),
            };
            *ctx = ctx.clone().filter(condition);
            Ok(())
        }
    }

    let builder = QueryBuilder::<Builder<User>>::new().allow_scope_filter("popular", Popular);
    let plan = builder.resolve_str("filter[popular]=active").unwrap();

    let query = apply_filters_and_sorts(User::query(), &plan, &UserColumns).unwrap();
    let debug = format!("{query:?}");

    assert!(debug.contains("status"), "{debug}");
    assert!(debug.contains("active"), "{debug}");
}

// #43
#[test]
fn a_trashed_filter_applies_the_soft_delete_column() {
    let builder = QueryBuilder::<Builder<User>>::new().allow_trashed_filter("trashed");
    let plan = builder.resolve_str("filter[trashed]=only").unwrap();

    let query = apply_filters_and_sorts(User::query(), &plan, &UserColumns).unwrap();
    let debug = format!("{query:?}");

    assert!(debug.contains("deleted_at"), "{debug}");
    assert!(debug.contains("Null"), "{debug}");
}

// #46 and #47
struct AggregateIncludes {
    calls: RefCell<Vec<String>>,
}

impl RelationMap<User> for AggregateIncludes {
    fn include(&self, query: Builder<User>, _path: &IncludePath) -> Option<Builder<User>> {
        Some(query)
    }

    fn include_aggregate(
        &self,
        query: Builder<User>,
        path: &IncludePath,
        aggregate: Aggregate,
    ) -> Option<Builder<User>> {
        let name = match aggregate {
            Aggregate::Sum => "sum",
            Aggregate::Max => "max",
            Aggregate::Min => "min",
            Aggregate::Avg => "avg",
        };
        self.calls
            .borrow_mut()
            .push(format!("{}:{name}", path.segments().join(".")));
        Some(query)
    }

    fn include_custom(&self, query: Builder<User>, path: &IncludePath) -> Option<Builder<User>> {
        self.calls
            .borrow_mut()
            .push(format!("custom:{}", path.segments().join(".")));
        Some(query)
    }
}

#[test]
fn an_aggregate_include_is_handed_to_the_application() {
    let builder = QueryBuilder::<Builder<User>>::new().allow_sum_include("posts");
    let plan = builder.resolve_str("include=postsSum").unwrap();

    let map = AggregateIncludes {
        calls: RefCell::new(Vec::new()),
    };
    let _ = apply_includes(User::query(), &plan, &map).unwrap();

    assert_eq!(map.calls.borrow().as_slice(), ["posts:sum"]);
}

#[test]
fn a_custom_include_is_handed_to_the_application() {
    let builder = QueryBuilder::<Builder<User>>::new().allow_custom_include("postsTotal");
    let plan = builder.resolve_str("include=postsTotal").unwrap();

    let map = AggregateIncludes {
        calls: RefCell::new(Vec::new()),
    };
    let _ = apply_includes(User::query(), &plan, &map).unwrap();

    assert_eq!(map.calls.borrow().as_slice(), ["custom:postsTotal"]);
}

#[test]
fn an_include_without_a_mapping_is_rejected() {
    let builder = QueryBuilder::<Builder<User>>::new().allow_sum_include("posts");
    let plan = builder.resolve_str("include=postsSum").unwrap();

    let err = apply_includes(User::query(), &plan, &UnmappedRelations)
        .err()
        .unwrap();
    assert!(matches!(err, QueryBuilderError::MalformedQuery(_)));
}

struct UnmappedRelations;

impl RelationMap<User> for UnmappedRelations {
    fn include(&self, _query: Builder<User>, _path: &IncludePath) -> Option<Builder<User>> {
        None
    }
}

#[test]
fn a_filter_group_is_applied_as_one_condition() {
    let builder = QueryBuilder::<Builder<User>>::new()
        .allow_filter("status")
        .allow_filter("id")
        .allow_filter_group("q", FilterGroup::or(["status", "id"]));
    let plan = builder.resolve_str("filter[q]=John").unwrap();

    assert_eq!(plan.groups.len(), 1);
    assert_eq!(plan.groups[0].members.len(), 2);

    let query = apply_filters_and_sorts(User::query(), &plan, &UserColumns).unwrap();
    let debug = format!("{query:?}");

    assert!(debug.contains("status"));
    assert!(debug.contains("id"));
    assert!(debug.contains("John"));
}

struct UserRelationFilters;

impl RelationMap<User> for UserRelationFilters {
    fn include(&self, query: Builder<User>, _path: &IncludePath) -> Option<Builder<User>> {
        Some(query)
    }

    fn filter_relation(
        &self,
        query: Builder<User>,
        relation: &str,
        column: &str,
        _mode: RelationFilterMode,
        values: &[String],
    ) -> Option<Builder<User>> {
        if relation != "posts" || column != "status" {
            return None;
        }
        let value = values.first().cloned().unwrap_or_default();
        Some(query.filter(col(column).eq(value)))
    }
}

#[test]
fn a_relation_filter_is_applied_through_the_relation_map() {
    let builder = QueryBuilder::<Builder<User>>::new().allow_relation_filter("posts.status");
    let plan = builder.resolve_str("filter[posts.status]=active").unwrap();

    assert_eq!(plan.filters[0].relation.as_ref().unwrap()[0], "posts");

    let query = apply_relation_filters(User::query(), &plan, &UserRelationFilters).unwrap();
    let debug = format!("{query:?}");

    assert!(debug.contains("status"));
    assert!(debug.contains("active"));
}

#[test]
fn an_allowed_column_without_a_mapping_is_rejected() {
    let builder = QueryBuilder::<Builder<User>>::new().allow_filter("unknown");
    let plan = builder.resolve_str("filter[unknown]=value").unwrap();

    let error = apply_filters_and_sorts(User::query(), &plan, &UserColumns).unwrap_err();

    assert!(matches!(
        error,
        QueryBuilderError::UnmappedColumn {
            column,
            operation,
        } if column == "unknown" && operation == "filter"
    ));
}

#[test]
fn an_allowed_sort_without_a_mapping_is_rejected() {
    let builder = QueryBuilder::<Builder<User>>::new().allow_sort("unknown");
    let plan = builder.resolve_str("sort=unknown").unwrap();

    let error = apply_filters_and_sorts(User::query(), &plan, &UserColumns).unwrap_err();

    assert!(matches!(
        error,
        QueryBuilderError::UnmappedColumn {
            column,
            operation,
        } if column == "unknown" && operation == "sort"
    ));
}

#[test]
fn applies_pagination_limit_and_offset() {
    let builder = QueryBuilder::<Builder<User>>::new().allow_pagination();
    let plan = builder.resolve_str("page[number]=3&page[size]=10").unwrap();

    let query = apply_pagination(User::query(), &plan);
    let debug = format!("{query:?}");

    assert!(debug.contains("limit: Some(10)"));
    assert!(debug.contains("offset: Some(20)"));
}

#[test]
fn pagination_clamps_values_beyond_the_representable_range() {
    let plan = ResolvedQueryPlan {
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

    let query = apply_pagination(User::query(), &plan);
    let debug = format!("{query:?}");

    assert!(debug.contains(&format!("limit: Some({})", i64::MAX)));
    assert!(debug.contains(&format!("offset: Some({})", i64::MAX)));
}

#[test]
fn absent_pagination_leaves_the_query_unlimited() {
    let plan = QueryBuilder::<Builder<User>>::new()
        .resolve_str("")
        .unwrap();

    let query = apply_pagination(User::query(), &plan);
    let debug = format!("{query:?}");

    assert!(debug.contains("limit: None"));
    assert!(debug.contains("offset: None"));
}

struct UserRelations {
    calls: RefCell<Vec<Vec<String>>>,
}

impl RelationMap<User> for UserRelations {
    fn include(
        &self,
        query: Builder<User>,
        path: &laravel_rust_query_builder::IncludePath,
    ) -> Option<Builder<User>> {
        self.calls.borrow_mut().push(path.segments().to_vec());
        match path.segments() {
            [relation] if relation == "posts" => Some(query.with(User::posts)),
            [relation, nested] if relation == "posts" && nested == "comments" => {
                Some(query.with(User::posts.with(Post::comments)))
            }
            _ => None,
        }
    }

    fn include_count(
        &self,
        query: Builder<User>,
        path: &laravel_rust_query_builder::IncludePath,
    ) -> Option<Builder<User>> {
        self.calls.borrow_mut().push(path.segments().to_vec());
        Some(query.with_count(User::posts))
    }

    fn include_exists(
        &self,
        query: Builder<User>,
        path: &laravel_rust_query_builder::IncludePath,
    ) -> Option<Builder<User>> {
        self.calls.borrow_mut().push(path.segments().to_vec());
        Some(query.with_exists(User::posts))
    }
}

#[test]
fn applies_root_and_nested_includes_through_typed_relations() {
    let builder = QueryBuilder::<Builder<User>>::new()
        .allow_include("posts")
        .allow_include("posts.comments");
    let plan = builder.resolve_str("include=posts,posts.comments").unwrap();
    let relations = UserRelations {
        calls: RefCell::new(Vec::new()),
    };

    let _query = apply_includes(User::query(), &plan, &relations).unwrap();

    assert_eq!(
        *relations.calls.borrow(),
        vec![
            vec!["posts".to_string()],
            vec!["posts".to_string(), "comments".to_string()]
        ]
    );
}

#[test]
fn applies_comparison_operators_to_the_query() {
    let cases = [
        (FilterOperator::Equal, "Eq"),
        (FilterOperator::NotEqual, "Ne"),
        (FilterOperator::LessThan, "Lt"),
        (FilterOperator::LessThanOrEqual, "Le"),
        (FilterOperator::GreaterThan, "Gt"),
        (FilterOperator::GreaterThanOrEqual, "Ge"),
    ];
    for (operator, symbol) in cases {
        let builder =
            QueryBuilder::<Builder<User>>::new().allow_filter_with_operator("id", operator);
        let plan = builder.resolve_str("filter[id]=7").unwrap();

        let query = apply_filters_and_sorts(User::query(), &plan, &UserColumns).unwrap();
        let debug = format!("{query:?}");

        assert!(
            debug.contains(symbol),
            "operator {operator:?} debug: {debug}"
        );
    }
}

#[test]
fn not_equal_with_several_values_becomes_not_in() {
    let builder = QueryBuilder::<Builder<User>>::new()
        .allow_filter_with_operator("id", FilterOperator::NotEqual);
    let plan = builder.resolve_str("filter[id]=7,8").unwrap();

    let query = apply_filters_and_sorts(User::query(), &plan, &UserColumns).unwrap();
    let debug = format!("{query:?}");

    // Laravel Rust renders the predicate as NOT (IN (...)), the same one as NOT IN.
    assert!(debug.contains("Not("), "debug: {debug}");
    assert!(debug.contains("In("), "debug: {debug}");
}

#[test]
fn applies_begins_with_and_ends_with_filters() {
    let builder = QueryBuilder::<Builder<User>>::new()
        .allow_begins_with_filter("status")
        .allow_ends_with_filter("status");
    let plan = builder
        .resolve_str("filter[status]=act&filter[status]=ive")
        .unwrap();

    let query = apply_filters_and_sorts(User::query(), &plan, &UserColumns).unwrap();
    let debug = format!("{query:?}");

    assert!(debug.contains("act"), "debug: {debug}");
    assert!(debug.contains("ive"), "debug: {debug}");
}

#[test]
fn applies_count_and_exists_includes_through_typed_relations() {
    let builder = QueryBuilder::<Builder<User>>::new()
        .allow_count_include("posts")
        .allow_exists_include("posts");
    let plan = builder
        .resolve_str("include=postsCount,postsExists")
        .unwrap();
    let relations = UserRelations {
        calls: RefCell::new(Vec::new()),
    };

    let _query = apply_includes(User::query(), &plan, &relations).unwrap();

    assert_eq!(
        *relations.calls.borrow(),
        vec![vec!["posts".to_string()], vec!["posts".to_string()]]
    );
}

#[test]
fn an_unmapped_include_path_is_rejected() {
    let builder = QueryBuilder::<Builder<User>>::new().allow_include("unknown");
    let plan = builder.resolve_str("include=unknown").unwrap();
    let relations = UserRelations {
        calls: RefCell::new(Vec::new()),
    };

    let error = apply_includes(User::query(), &plan, &relations).unwrap_err();

    assert!(matches!(error, QueryBuilderError::MalformedQuery(_)));
}
