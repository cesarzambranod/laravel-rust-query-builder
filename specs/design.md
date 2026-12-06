# Diseño — laravel-rust-query-builder

## Flujo

```
query string ──query_params──▶ RawQueryParams ──builder──▶ ResolvedQueryPlan<Ctx> ──integrations──▶ ORM
             (parseo, sin        (validación contra          (plan validado y
              validación)         allowlists + handlers)      autocontenido)
```

## Capas

| Módulo | Responsabilidad | Fase |
|---|---|---|
| `query_params` | Decodifica el query string y lo lleva a `RawQueryParams`. No valida contra allowlists. | 2 |
| `plan` | Estructuras ya validadas que produce el builder. | 1 |
| `builder` | `QueryBuilder<Ctx>` con allowlists deterministas y los traits `FilterHandler<Ctx>` / `SortHandler<Ctx>`. | 1 (traits), 3 (motor) |
| `error` | `QueryBuilderError`. | 1 |
| `integrations` | Adaptador para extractors y ORM de Laravel Rust, tras la feature `integrations`. | 4 |

`query_params`, `plan`, `builder` y `error` son el núcleo: no dependen de HTTP ni de base de datos.

## Tipos del núcleo

```rust
// error
pub enum QueryBuilderError {
    DisallowedFilter(String),
    DisallowedSort(String),
    DisallowedInclude(String),
    DisallowedField(String),
    InvalidFilterValue { filter: String, value: String, reason: String },
    MalformedQuery(String),
}

// builder — Ctx es el tipo de consulta del ORM que pasa la integración
pub trait FilterHandler<Ctx>: Send + Sync {
    fn apply(&self, ctx: &mut Ctx, field: &str, values: &[String]) -> Result<(), QueryBuilderError>;
}
pub trait SortHandler<Ctx>: Send + Sync {
    fn apply(&self, ctx: &mut Ctx, field: &str, direction: SortDirection);
}

// plan
pub enum SortDirection { Asc, Desc }
pub struct AppliedSort<Ctx> {
    pub field: String,
    pub direction: SortDirection,
    pub handler: Option<Arc<dyn SortHandler<Ctx>>>,   // None = sort por columna
}
pub enum FilterMode<Ctx> { Exact, Partial, Custom(Arc<dyn FilterHandler<Ctx>>) }
pub struct AppliedFilter<Ctx> {
    pub field: String,
    pub mode: FilterMode<Ctx>,
    pub values: Vec<String>,
}
pub struct IncludePath(Vec<String>);                   // "posts.comments" → ["posts", "comments"]
pub struct ResolvedQueryPlan<Ctx> {
    pub filters: Vec<AppliedFilter<Ctx>>,
    pub sorts: Vec<AppliedSort<Ctx>>,
    pub includes: Vec<IncludePath>,
    pub fields: BTreeMap<Option<String>, Vec<String>>, // None = recurso raíz (`fields=id,name`)
}
```

Contrato del motor (Fase 3):

```rust
QueryBuilder::<Ctx>::new()
    .allow_filter("status")                 // Exact
    .allow_partial_filter("name")
    .allow_custom_filter("age", handler)
    .allow_sort("name")
    .allow_custom_sort("distance", handler)
    .allow_include("posts.comments")
    .allow_fields("posts", ["id", "title"])
    .default_sort("-created_at")
    .resolve(&raw_params) -> Result<ResolvedQueryPlan<Ctx>, QueryBuilderError>
```

## Reglas de parseo (Fase 2)

- Se decodifica el query string como formulario con `form_urlencoded` (`+` → espacio, `%XX` → byte) antes de dividir listas.
- `filter[<nombre>]` y `fields[<recurso>]` aceptan un único nivel de corchetes; el nombre puede contener puntos (`user.role`). Cualquier clave que empiece por `filter[`, `sort[`, `include[` o `fields[` y no tenga esa forma es `MalformedQuery`. `sort` e `include` no aceptan corchetes, y `filter` sin corchetes tampoco.
- Las listas se dividen por comas, se recortan espacios y se descartan los tokens vacíos.
- Una lista presente que queda sin tokens (`filter[status]=`, `sort=`) es `MalformedQuery`: se falla en cerrado, nunca se interpreta como "sin filtro".
- Los parámetros de nivel superior desconocidos se ignoran.
- Una clave repetida (`include=a&include=b`) acumula sus valores en el orden recibido.

## Compatibilidad con spatie/laravel-query-builder

Referencia: spatie 7.3.10 (commit `0593f3d`, 2026-12-03). Las rutas citadas son de ese repositorio.

| Tema | spatie 7.3.10 | Este crate | Estado |
|---|---|---|---|
| Filtro al registrar solo el nombre | `partial` (`src/Concerns/FiltersQuery.php:21`) | `Exact` | Decidido: `Exact` |
| `filter=status` (sin corchetes) | Se ignora (`src/QueryBuilderRequest.php:129`) | `MalformedQuery` | Intencional |
| `filter[a][b]=x` | La clave `a` no está permitida → `InvalidFilterQuery` | `MalformedQuery` | Intencional |
| Valores de filtro | Divide por `,` sin recortar y conserva tokens vacíos; `filter[x]=` filtra por `''` (`src/AllowedFilter.php:249`) | Divide por `,`, recorta, descarta vacíos; lista vacía → `MalformedQuery` | Intencional |
| `sort=`, `include=`, `fields=` vacíos | Se tratan como ausentes y aplica `default_sort` (`src/QueryBuilderRequest.php:28`, `src/Concerns/SortsQuery.php:38`) | `MalformedQuery` | Decidido: `MalformedQuery` |
| `sort=--name` | Se acepta como `name` descendente (`src/Concerns/SortsQuery.php:59`) | `DisallowedSort` | Intencional |
| Rutas include con segmentos vacíos (`posts..comments`, `.posts`, `posts.`) | No documentado | `MalformedQuery` | Endurecimiento |
| Orden de los filtros | Orden de registro (`src/Concerns/FiltersQuery.php:33`) | Orden alfabético de clave | Intencional (RNF-02.3) |
| Modo permisivo | `disable_invalid_*_query_exception` desactiva el rechazo (`src/Concerns/FiltersQuery.php:60`) | Siempre estricto | Intencional (RF-02) |
| Includes anidados | Permitir `posts.comments` permite `posts` (`src/Concerns/AddsIncludesToQuery.php:54`) | Coincidencia exacta | Decidido: coincidencia exacta |
| `fields=id,name` | Clave raíz `_`; allowlist calificada `tabla.campo` (`src/QueryBuilderRequest.php:86`, `src/Concerns/AddsFieldsToQuery.php:101`) | `None` = raíz; allowlist por recurso | Equivalente |
| Mensajes de error | HTTP 400 con los nombres rechazados y los permitidos (`src/Exceptions/InvalidFilterQuery.php:23`) | Error tipado con un nombre, sin revelar la allowlist | Decidido: sin revelar la allowlist |
| Tipado de valores | `'true'`/`'false'` → booleanos; sin validación de tipos | Cadenas; el handler valida y devuelve `InvalidFilterValue` | Intencional (RF-03) |
| Nombres de parámetros y delimitador | Configurables (`config/query-builder.php`) | Fijos | Fuera de alcance |

### Funciones de spatie no portadas

Filtros `beginsWith`, `endsWith`, `scope`, `trashed`, `operator` (incluido el dinámico), `groupOr`/`groupAnd`, `belongsTo`, alias (`internalName`), `ignore`, `nullable`, `default`. Includes `Count`/`Exists`/`Min`/`Max`/`Sum`/`Avg` e includes personalizados. `append` ya no se consume en el núcleo de spatie 7.3.10: solo quedan el lector `appends()` y la excepción.

No están en los requisitos; se añaden solo si se piden (O-5).

## Decisiones de diseño

| # | Decisión | Motivo |
|---|---|---|
| D-1 | `Ctx` es el tipo de consulta del ORM y lo aporta la integración; el núcleo no lo conoce. | Desacopla el núcleo del ORM (RNF-02.2). |
| D-2 | El plan transporta los handlers (`Arc<dyn …>`) en vez de dejarlos en el builder. | El plan queda autocontenido: la integración solo necesita el plan y `Ctx`. Sin `Box<dyn Any>` (RNF-02.1). |
| D-3 | `FilterMode<Ctx>` lleva el handler en `Custom`; `AppliedSort` lo lleva en `Option`. | Los filtros exactos y parciales no necesitan handler; el sort por columna tampoco. |
| D-4 | Los handlers personalizados separan `validate()` y `apply()`. | `resolve()` ejecuta toda validación antes de producir el plan; `apply()` solo muta después de que el plan completo sea válido. Los handlers sin validación personalizada deben preservar el comportamiento por defecto seguro de aceptación. |
| D-5 | Los errores son dueños de sus datos (`String`, sin lifetimes). | Simplifica `Result<T>` en la API pública. |
| D-6 | Mensajes de error y documentación del código en inglés; especificaciones en español. | El README ya está en inglés y es la convención de un crate open source. |
| D-7 | Decodificación de formulario con el crate `form_urlencoded`. | Es el decodificador estándar de query strings (`+`, `%XX`, UTF-8 inválido sin panic); evita escribir a mano un decodificador de porcentajes. |
| D-8 | Las claves repetidas acumulan valores en orden. | No descarta entrada en silencio ni deja ambigüedad; todos los valores pasan por las allowlists. |
| D-9 | El crate no expone helper de código HTTP ni variantes nuevas en `0.1.x`; el mapeo `QueryBuilderError` → 400/422 vive en la aplicación y se documenta en el README y en el doc del enum. | Añadir API o variantes en un patch rompe la compatibilidad SemVer `0.1.x` (matches exhaustivos). |
| D-10 | El adaptador SeaORM sigue reportando un `ColumnMap` incompleto como `MalformedQuery` en `0.1.x`. | Una variante propia (p. ej. `UnmappedColumn`) es un cambio incompatible; se decide en `0.2.0`. |
| D-11 | Includes y fields relacionados se validan y transportan en el plan; la carga/proyección ORM de cada relación permanece en la app. `include_column` solo mapea el primer segmento del include a una columna explícita de la entidad raíz. | El crate no conoce los tipos de entidades relacionadas ni puede materializarlas en el `Select` tipado de SeaORM; la estrategia de eager loading debe ser elegida por la app. |
| D-12 | La integración nativa con Laravel Rust vive detrás de una feature opcional y fija `laravel-rust = 0.2.0` exacto; la aplicación habilita su driver y SQLite solo se activa como driver de desarrollo para los tests. | Aísla la API 0.x y el motor de base de datos del build base; Laravel Rust 0.2.0 requiere un driver al compilar `database`. |
| D-13 | El adaptador toma el query crudo de `Request::uri().query()`, aplica filtros/sorts con un mapa explícito y despacha includes por un `RelationMap` implementado para cada modelo. | `Request::query<T>()` es tipado/leniente; `Builder<Model>::with` recibe relaciones generadas estáticamente, no nombres dinámicos. |
| D-14 | Fields se conservan en `ResolvedQueryPlan` pero no se aplican a `Builder<Model>`. | Laravel Rust no permite `select` en queries que hidratan modelos; proyecciones usan `db::table` con un tipo `FromRow` de la aplicación. |

## Preguntas abiertas

- [x] O-1 Filtro por defecto: `Exact` (aprobado el 2026-12-05).
- [x] O-2 Listas presentes pero vacías: `MalformedQuery` (aprobado el 2026-12-05).
- [x] O-3 Includes: coincidencia exacta (aprobado el 2026-12-05).
- [x] O-4 Mensajes de error: sin revelar la allowlist (aprobado el 2026-12-05).
- [x] O-5 Funciones de spatie no portadas: ninguna entra en el alcance (aprobado el 2026-12-05).
- [x] API Laravel Rust 0.2.0: `Model::query() -> Builder<Model>`, `Request::uri().query()` para el query crudo, `Builder::with` para relaciones tipadas; integración opcional y acotada en T4.6.
- [x] Validar el plan completo antes de tocar `Ctx`: no, se mantiene D-4 (aprobado el 2026-12-05).
- [ ] ¿`DisallowedField` debe incluir el recurso (`fields[posts]`)? Hoy solo lleva el nombre del campo; cambiarlo rompe la variante. Candidato para `0.2.0`.
- [ ] ¿Variante propia para el mapping de columna faltante en SeaORM? Hoy es `MalformedQuery`, que la aplicación mapea a 400 aunque es un fallo de configuración del servidor (D-10). Candidato para `0.2.0`.
