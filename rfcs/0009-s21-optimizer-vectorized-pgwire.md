# RFC-0009: Optimizador por Costos, Ejecución Vectorizada, Wire Protocol Postgres y YCSB/TPC-C (`michi-sql`) — S21

- **Estado**: Implemented
- **Slice**: S21 (Cierre de **Ciclo E · Escala y lenguaje completo**)
- **Crate(s)**: `michi-sql`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Cerrar el **Ciclo E** con un **optimizador por costos** alimentado por histogramas equi-profundidad y *sketches* HyperLogLog propios (cero dependencias), un motor de **ejecución vectorizada por lotes (`ColumnBatch`)**, **`EXPLAIN (ANALYZE, TRACE)`** con filas reales y microsegundos por operador, un **wire protocol Postgres v3** mínimo sobre TCP (`StartupMessage`, `SimpleQuery`, `RowDescription`, `DataRow`, `CommandComplete`, `ReadyForQuery`) para aceptar conexiones reales de `psql`, utilidades de importación/exportación **CSV** y benchmarks propios **YCSB** y **TPC-C**.

## 2. Diseño detallado

- **Estadísticas y Optimizador (`opt.rs`)**:
  - `HyperLogLog` (1024 registros con `xxhash64`) para estimación de cardinalidad distinta `NDV`.
  - `EquiDepthHistogram` para estimación de selectividad de predicados de rango (`<`, `>`, `BETWEEN`) e igualdad (`1 / NDV`).
  - Selección de orden de `JOIN` (DP / menor cardinalidad estimada) y elección de ruta de acceso (`IndexLookup` vs `RangeScan` vs `FullScan`).
- **Ejecución Vectorizada (`vec_exec.rs`)**:
  - `ColumnBatch { cols: Vec<ColumnVector>, len: usize }` con lotes de 1024 filas, predicados en máscara de bits (`SelectionVector`) y agregaciones vectorizadas.
  - `ExplainTrace` registrando `{ operator, est_rows, actual_rows, elapsed_us }` para `EXPLAIN (ANALYZE, TRACE)`.
- **Wire Protocol Postgres v3 (`pgwire.rs`)**:
  - Codificación/decodificación de mensajes PG v3 (`'Q'`, `'T'`, `'D'`, `'C'`, `'Z'`, `'E'`) sobre `TcpListener`/`TcpStream` (sin crates externos) y prueba de extremo a extremo contra un cliente PG v3 sobre loopback.
- **CSV + Benchmarks YCSB/TPC-C (`bench.rs`)**:
  - Import/export CSV con escape RFC 4180.
  - Carga YCSB (A/B/C) y transacciones TPC-C (`NewOrder`, `Payment`, `OrderStatus`) con métricas de ops/s y p99.

## 3. Criterios de aceptación verificables

- Tests unitarios: HLL error < 10%, selectividad por histograma, optimizador eligiendo plan de menor costo, ejecución vectorizada coincidiendo con el evaluador por filas, handshake/query PG v3 sobre TCP real, CSV roundtrip y TPC-C correcto.
- **Comando de demostración**: `michi bench sql --seed 42` y `michi shell --pgwire-test` con `status: OK`.

## 4. Fuera de alcance

- Codegen JIT x86-64 propio para expresiones (→ **Ciclo F: S22**).
