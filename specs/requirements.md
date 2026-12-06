# Requisitos — laravel-rust-query-builder

Port idiomático en Rust de `spatie/laravel-query-builder` para el ecosistema Laravel Rust.
El núcleo (parseo → validación → plan) es puro: no conoce HTTP ni base de datos.

Cada criterio se verifica con un test automatizado salvo que indique otra cosa.
Referencia de comportamiento: spatie/laravel-query-builder 7.3.10 (commit `0593f3d`). Las divergencias deliberadas están en `design.md`.

## RF-01 Parsing de query string

| ID | Criterio de aceptación |
|---|---|
| RF-01.1 | `filter[status]=active` produce el filtro `status` con los valores `["active"]`. |
| RF-01.2 | `filter[status]=active,pending` produce `["active", "pending"]`, en el orden recibido. |
| RF-01.3 | `filter[user.role]=admin` produce la clave `user.role` (la ruta anidada se conserva tal cual). |
| RF-01.4 | `sort=name,-created_at` produce `[("name", Asc), ("created_at", Desc)]`, en el orden recibido. |
| RF-01.5 | Sin `sort` en la query se aplica `default_sort`; con `sort`, `default_sort` se ignora. |
| RF-01.6 | `include=roles,posts.comments` produce las rutas `[roles]` y `[posts, comments]`. |
| RF-01.7 | `fields[posts]=id,title` produce los campos del recurso `posts`; `fields=id,name`, los del recurso raíz. |
| RF-01.8 | `filter` sin corchetes, con corchetes vacíos, malformados o anidados (`filter=status`, `filter[]=x`, `filter[a][b]=x`, `filter[a=x`) y las listas presentes pero vacías (`filter[status]=`, `sort=`) producen `Err(MalformedQuery)`. Los parámetros de nivel superior desconocidos se ignoran. Nunca panic. |

## RF-02 Seguridad: allowlists

| ID | Criterio de aceptación |
|---|---|
| RF-02.1 | Un filtro no registrado devuelve `Err(DisallowedFilter(nombre))`. |
| RF-02.2 | Un sort no registrado devuelve `Err(DisallowedSort(nombre))`, sin el prefijo `-`. |
| RF-02.3 | Un include no registrado devuelve `Err(DisallowedInclude(ruta))`. |
| RF-02.4 | Un campo no registrado devuelve `Err(DisallowedField(campo))`. |
| RF-02.5 | El plan resultante nunca contiene un identificador ausente de las allowlists. |
| RF-02.6 | Los parámetros de nivel superior desconocidos (`page`, `limit`, …) se ignoran. |
| RF-02.7 | Las allowlists son la única fuente de nombres de columna: el núcleo no acepta SQL ni identificadores que no provengan de ellas. |

## RF-03 Extensibilidad y tipado

| ID | Criterio de aceptación |
|---|---|
| RF-03.1 | Un filtro `Exact` entrega los valores tal cual, sin comodines. |
| RF-03.2 | Un filtro `Partial` entrega los valores al adaptador, que construye el patrón de coincidencia parcial. |
| RF-03.3 | Un `FilterHandler<Ctx>` personalizado recibe `Ctx`, campo y valores; un valor de tipo inválido devuelve `Err(InvalidFilterValue { filter, value, reason })`. |
| RF-03.4 | Un `SortHandler<Ctx>` personalizado recibe `Ctx`, campo y `SortDirection`. |
| RF-03.5 | La validación de tipos ocurre antes de ejecutar la consulta: si un handler devuelve error, la consulta no se ejecuta. |
| RF-03.6 | El orden es determinista: los filtros se aplican por orden de clave; los sorts, en el orden recibido. |
| RF-03.7 | Los handlers personalizados exponen `validate()` antes de `apply()`; toda validación termina antes de mutar `Ctx`. |
| RF-03.8 | `src/integrations/http.rs` acepta pares `&[(String, String)]` sin acoplar el core a Axum ni Laravel Rust. |

## RF-04 Errores tipados

| ID | Criterio de aceptación |
|---|---|
| RF-04.1 | `QueryBuilderError` tiene las variantes `DisallowedFilter`, `DisallowedSort`, `DisallowedInclude`, `DisallowedField`, `InvalidFilterValue` y `MalformedQuery`, y satisface `std::error::Error` + `Display` mediante `thiserror`. |
| RF-04.2 | El mensaje de cada error de allowlist incluye el identificador rechazado. |
| RF-04.3 | `InvalidFilterValue` incluye filtro, valor y motivo. |
| RF-04.4 | Cada variante expone el contexto suficiente para que la aplicación construya una respuesta HTTP: identificador rechazado (campo, ruta o valor) y motivo. La forma de las variantes no cambia dentro de la serie `0.1.x`. |

## RF-05 Integración opcional con Laravel Rust 0.2.0

| ID | Criterio de aceptación |
|---|---|
| RF-05.1 | La feature `laravel-rust` habilita una dependencia exacta opcional en `laravel-rust = 0.2.0`; el build por defecto y el núcleo no dependen del framework. La aplicación habilita su driver; SQLite se usa solo en las dependencias de desarrollo para probar. |
| RF-05.2 | El adaptador lee el query string crudo de `Request::uri()` y usa el parser estricto del crate; no usa `Request::query<T>()`, que es una extracción tipada con fallbacks lenientes. |
| RF-05.3 | Filtros y sorts de `Builder<Model>` solo aceptan columnas resueltas mediante un `ColumnMap` explícito; los valores continúan como binds del query builder, nunca SQL interpolado. |
| RF-05.4 | Los includes requieren un `RelationMap<Model>` explícito que despacha rutas permitidas a relaciones tipadas de Laravel Rust (`Builder::with`). Una ruta sin mapeo devuelve error. |
| RF-05.5 | El adaptador no proyecta `fields` sobre `Builder<Model>`: Laravel Rust hidrata todos los campos del modelo y ese builder no expone `select`. Los fields permanecen en el plan para su uso en la capa de aplicación o una query `db::table`/`FromRow`. |

## RNF-01 Cero panics

| ID | Criterio de aceptación |
|---|---|
| RNF-01.1 | Ninguna entrada de usuario, malformada o no ASCII, provoca panic: toda función pública que procese entrada devuelve `Result`. |
| RNF-01.2 | `clippy::unwrap_used`, `expect_used`, `panic` e `indexing_slicing` están negados fuera del código de test (configuración `[lints]` de `Cargo.toml`). |

## RNF-02 Rust idiomático y desacoplado

| ID | Criterio de aceptación |
|---|---|
| RNF-02.1 | `#![forbid(unsafe_code)]` en la raíz del crate y ningún uso de `Box<dyn Any>`. |
| RNF-02.2 | El núcleo compila y pasa todos sus tests sin servidor HTTP ni base de datos: no hay dependencias de framework ni de ORM. |
| RNF-02.3 | Las allowlists y los planes iteran de forma determinista: `BTreeMap`/`BTreeSet`, sin `HashMap` en el núcleo. |

## RNF-03 Integración continua

Se verifica con la ejecución del workflow de GitHub Actions, no con un test del crate.

| ID | Criterio de aceptación |
|---|---|
| RNF-03.1 | Cada `push` y `pull_request` hacia `main` y `develop` ejecuta `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --all-features` y `cargo test --doc --all-features`. |
| RNF-03.2 | Un job levanta `postgres:16` como servicio y ejecuta `cargo test --features sea-orm` con `DATABASE_URL` apuntando a ese servicio. |

## Fuera de alcance

- Paginación, búsqueda de texto completo y agregaciones.
- Autenticación/autorización: el crate solo valida contra allowlists, no decide permisos.
- Migración de datos ni ejecución de SQL: el núcleo produce un plan, no una consulta.
