# RFC-0021: SQL Relacional Persistente en `michi serve` sobre WAL Durable (`michi-sql`) — S33

- **Estado**: Implemented
- **Ticket**: `MICHI-033`
- **Slice**: S33 (Ciclo H · Endurecimiento a producción)
- **Crate(s)**: `michi-sql`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Conectar el motor SQL relacional completo (`RelDb`: `CREATE TABLE`, `ALTER TABLE`, `DROP TABLE`, `INSERT`, `UPDATE`, `DELETE FROM`, `SELECT`, `JOIN`, `GROUP BY`, `HAVING`, `ORDER BY`, `LIMIT`, CTEs, *window functions*, `Decimal` exacto) directamente dentro del daemon multi-cliente **`michi serve`** sobre Postgres v3 wire protocol, respaldado por un **WAL durable CRC32C con `fsync` y replay automático tras reinicio (`DurableRelDb`)**.

## 2. Diseño detallado

- Hacer `UdfFn` `Send + Sync` en `crates/michi-sql/src/rel.rs` para que `RelDb` sea compartible de forma segura entre hilos de clientes TCP.
- Crear `DurableRelDb` envolviendo `RelDb` + `Option<michi_wal::Wal>`:
  - Al abrir (`DurableRelDb::open(path)`), reproduce todos los registros SQL confirmados del WAL reconstruyendo catálogo, tablas y filas intactas.
  - Al ejecutar sentencias DDL/DML (`CREATE`, `ALTER`, `DROP`, `INSERT`, `UPDATE`, `DELETE`), persiste la sentencia en el WAL con CRC32C + `fsync` únicamente tras ejecución válida.
- Enrutamiento unificado en `crates/michi-sql/src/server.rs`:
  - Consultas KV/transaccionales (`PUT`, `GET`, `BEGIN`, `COMMIT`, `ROLLBACK`, `SELECT ... FROM kv`, `GC`, `STATS`, `EXPLAIN`) → `Session` (MVCC + SSI WAL).
  - Sentencias relacionales (`CREATE TABLE`, `INSERT`, `UPDATE`, `DELETE FROM`, `ALTER`, `DROP`, `WITH`, `SELECT ... FROM <tabla>`) → `Arc<Mutex<DurableRelDb>>` (WAL relacional durable).

## 3. Criterios de aceptación verificables

- Tests unitarios y de integración: múltiples clientes Postgres v3 creando tablas, insertando, actualizando y consultando con `JOIN` + `GROUP BY` + `Decimal`, apagando y reiniciando `michi serve` sobre el mismo directorio/WAL y validando persistencia 100% exacta.
- **Comando de demostración**: `michi serve --rel-selftest --seed 42` con `tables=2 join_rows=... persisted_after_restart=true status: OK`.
