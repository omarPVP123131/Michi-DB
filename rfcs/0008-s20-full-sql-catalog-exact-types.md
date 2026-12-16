# RFC-0008: SQL Completo — Catálogo, Binder, Tipos Exactos, CTEs, Window Functions, UDFs y Migraciones (`michi-sql`) — S20

- **Estado**: Implemented
- **Slice**: S20 (Ciclo E · Escala y lenguaje completo)
- **Crate(s)**: `michi-sql`, `michi-cli`
- **Autor**: Omar Palomares
- **Fecha**: 2026-12-15

## 1. Resumen

Evolucionar `michi-sql` desde el SQL fino de S11 hacia un **motor SQL relacional completo** sin dependencias externas: catálogo de esquemas (`CREATE TABLE`, `DROP TABLE`, `ALTER TABLE`), **binder** con resolución y chequeo estático de tipos, **tipo numérico exacto `Decimal`** (aritmética decimal exacta `i128` con escala fija, sin error binario `0.1 + 0.2 != 0.3`), `INSERT`/`UPDATE`/`DELETE`/`SELECT`, **`INNER/LEFT JOIN`**, **`GROUP BY` + agregaciones** (`COUNT`, `SUM`, `AVG`, `MIN`, `MAX`), **CTEs (`WITH ... AS (...)`)**, **window functions** (`ROW_NUMBER()`, `RANK()`, `SUM(...) OVER (PARTITION BY ... ORDER BY ...)`), **UDFs** registrables y **migraciones versionadas** (`schema_migrations`).

## 2. Motivación y relación con el Norte

Con S17–S19 ya existe la capa distribuida multi-shard y multi-región. S20 convierte `michi-sql` en un verdadero lenguaje relacional tipado capaz de expresar cargas financieras y analíticas reales con exactitud decimal garantizada, dejando listo el terreno para el optimizador por costos + ejecución vectorizada + wire protocol Postgres de **S21**.

## 3. Diseño detallado

- **Tipos (`types.rs`)**: `SqlType` (`Int`, `Decimal(scale)`, `Text`, `Bool`), `SqlValue` (`Null`, `Int(i64)`, `Decimal(Decimal)`, `Text(String)`, `Bool(bool)`). `Decimal { mantissa: i128, scale: u8 }` con suma/resta/multiplicación/división exacta y formateo canónico.
- **Catálogo y Migraciones (`catalog.rs`)**: `TableSchema { name, columns, primary_key }`, `Catalog` persistible, `Migration { version, name, up_sql }` con registro idempotente y chequeo de orden.
- **Binder (`binder.rs`)**: valida tablas, columnas, tipos en expresiones, compatibilidad en `INSERT`/`UPDATE` y nombres en `JOIN`/`CTE` devolviendo errores con `Span`.
- **Motor Relacional (`rel.rs`)**:
  - `CREATE TABLE`, `INSERT INTO ... VALUES ...`, `UPDATE ... SET ... WHERE ...`, `DELETE FROM ... WHERE ...`.
  - `SELECT` con proyecciones aritméticas, alias (`AS`), `INNER JOIN` / `LEFT JOIN`, `GROUP BY` + `HAVING`, `WITH cte AS (...)`, `ROW_NUMBER() / RANK() / SUM() OVER (...)`, y `UdfRegistry` (`UPPER`, `LOWER`, `ABS`, `COALESCE`, más UDFs personalizadas del usuario).

## 4. Criterios de aceptación verificables

- Tests unitarios:
  1. Exactitud decimal (`0.10 + 0.20 == 0.30`, multiplicación/división exacta, sin pérdida binaria).
  2. DDL + `INSERT`/`UPDATE`/`DELETE` + chequeo de tipos del binder con `Span`.
  3. `INNER JOIN` + `LEFT JOIN` + `GROUP BY` + agregaciones.
  4. CTE (`WITH`) + *window functions* (`ROW_NUMBER()`, `RANK()`, `SUM() OVER (PARTITION BY ...)`).
  5. UDF personalizada + migraciones versionadas idempotentes.
- **Comando de demostración**: `michi shell --sql-full` ejecutando el flujo completo (migraciones → DDL → `Decimal` exacto → `JOIN` → CTE → *window functions* → UDF) con `status: OK`.

## 5. Fuera de alcance

- Optimizador por costos con histogramas/sketches, ejecución vectorizada, wire protocol Postgres (`psql`) y TPC-C/YCSB (→ **S21**).
