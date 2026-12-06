# Plan de trabajo — laravel-rust-query-builder

Cada tarea de código sigue TDD: test que falla → implementación mínima → refactor con los tests en verde.
Referencia de comportamiento: spatie/laravel-query-builder 7.3.10 (commit `0593f3d`); divergencias en `design.md`.
Verificación al cierre de cada fase:

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo test --doc --all-features
```

## Fase 1 — Inicialización, tipos base y errores

- [x] T1.1 Inicializar el crate (`cargo init --lib` sobre el repo existente), añadir `thiserror` y configurar `[lints]`.
- [x] T1.2 Declarar la estructura de módulos (`error`, `plan`, `query_params`, `builder`) y `#![forbid(unsafe_code)]`.
- [x] T1.3 `QueryBuilderError` con tests de `Display` y de `std::error::Error`.
- [x] T1.4 Tipos base de `plan` y traits `FilterHandler<Ctx>` / `SortHandler<Ctx>` con tests.
- [x] T1.5 Verificación de la fase.

## Fase 2 — Parser de `RawQueryParams`

- [x] T2.1 `RawQueryParams::parse` para `filter[...]` (valores por comas, claves anidadas, claves malformadas).
- [x] T2.2 `sort`, `include` y `fields` (con y sin recurso).
- [x] T2.3 Casos borde: claves vacías, corchetes malformados, comas, espacios, entradas no ASCII y codificación de formulario.
- [x] T2.4 Verificación de la fase.

## Fase 3 — Motor `QueryBuilder`

- [x] T3.1 Allowlists (`BTreeMap`/`BTreeSet`) y rechazos `Disallowed*`.
- [x] T3.2 `default_sort` y resolución de sorts.
- [x] T3.3 Handlers: `Exact`, `Partial`, personalizados, y validación de tipos (`InvalidFilterValue`).
- [x] T3.4 Verificación de la fase.

## Fase 4 — Documentación e integración

- [x] T4.1 `README.md` con ejemplos y doc-tests.
- [x] T4.2 Esqueleto de `integrations` tras la feature `integrations`.
- [x] T4.3 Verificación final (`cargo test --all-features`, clippy, fmt).
- [x] T4.4 Adaptador SeaORM mínimo (`feature = "sea-orm"`, mapeo explícito de columnas, aplica filtros/sorts). Includes/fields quedan en la app por ser específicos de entidad.
- [x] T4.5 Ergonomía: `RawQueryParams::from_pairs`, `QueryBuilder::resolve_str/resolve_pairs/apply_custom_handlers`, `apply_plan` (root fields) en SeaORM.
- [x] T4.6 Integración opcional Laravel Rust 0.2.0: parser desde `Request::uri().query()`, filtros/sorts con `ColumnMap<Model>` y includes mediante `RelationMap<Model>` que despacha a relaciones tipadas. Fields quedan en el plan; no se proyectan en `Builder<Model>`. Ver RF-05 y D-12–D-14.
- [x] T4.10 Implementar `src/integrations/http.rs` para pares `&[(String, String)]`.
- [x] T4.7 Decidir D-4: se mantiene el paso único (aprobado el 2026-12-05).
- [x] T4.9 Verificar en tests que `ResolvedQueryPlan` conserva includes anidados y fields por recurso, y que SeaORM resuelve el segmento raíz de un include mediante un mapeo explícito de columna. La carga/proyección de entidades relacionadas sigue siendo responsabilidad de la app; el crate no promete un loader genérico ni ausencia de N+1.
- [x] T4.8 Verificación real DB (SQLite + Postgres docker compose) y commit.

## Release v0.1.1 — CI y documentación

Fase 1 del plan de releases. Trazabilidad: se vincula al PR de esta rama al abrirlo.

- [x] R1.1 Sincronizar la spec con GitHub: no hay issues ni milestones; el único artefacto es el PR #1 (mergeado) y no contradice `specs/`.
- [x] R1.2 CI (`.github/workflows/ci.yml`): jobs `fmt`, `clippy`, `test`, `doc-test` y `postgres` (servicio `postgres:16`) en `push` y `pull_request` hacia `main` y `develop` (RNF-03).
- [x] R1.3 README: "Scope & Architecture Notes" sustituye a "Current scope, limitations, and known risks"; `License` queda solo con `MIT`; comandos de desarrollo alineados con CI. No hay banner en `assets/` ni `docs/`.
- [x] R1.4 Ergonomía de `QueryBuilderError`: todas las variantes exponen identificador rechazado y motivo; el mapeo 400/422 se documenta sin tocar la API (D-9, D-10; RF-04.4).
- [x] R1.5 Verificación local completa, incluida Postgres real.
- [x] R1.6 PR hacia `main` con CI en verde. Absorbido en el release v0.2.0: 0.1.1 nunca se publicó por separado.

## Release v0.2.0 — Relaciones y proyecciones

Fase 2 del plan de releases: helpers de `includes` y `fields` en `ResolvedQueryPlan` y utilidades opcionales en `integrations::sea_orm`.

- [x] V2.1 Helpers en `ResolvedQueryPlan`: `includes_root`, `includes_by_depth`, `fields_for_resource`, `root_fields`.
- [x] V2.2 `include_column` en `integrations::sea_orm`: resuelve el segmento raíz de un `IncludePath` a una columna mapeada; la carga relacional y su estrategia de consultas quedan en la app.
- [x] V2.3 Verificación: `fmt`, `clippy`, `test`, `doc-test` y `postgres` en verde.

## Release v0.3.0 — Integración Laravel Rust

- [x] V3.1 Incluir en las notas de release las capacidades de relaciones/proyecciones y el adaptador Laravel Rust.
- [x] V3.2 Actualizar la versión del crate y los ejemplos de instalación a `0.3.0`.
- [x] V3.3 Ejecutar los checks de release (`fmt`, `clippy`, tests, doctests y empaquetado).
- [x] V3.4 Abrir el PR #6 (`release/0.3.0` → `main`).
- [ ] V3.5 Mergear el PR y publicar el tag del release.
