# RFC-0019: Almacenamiento Desagregado (Compute/Page-Server) y Driver Cliente con Pooling (`michi-sql`, `michi-cli`) — S31

- **Estado**: Implemented
- **Slice**: S31 (Ciclo G · Camino a producción)
- **Crate(s)**: `michi-sql`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Desacoplar la capa de cómputo del almacenamiento persistente y entregar un **driver cliente nativo** reutilizable sobre el servidor unificado de S30 (cero dependencias externas):

1. **Arquitectura desagregada Compute / Page-Server (`crates/michi-sql/src/disagg.rs`)**:
   - `PageServer`: nodo de almacenamiento dedicado por TCP que versiona páginas `(page_id, lsn)` en disco con integridad CRC32C, sirve lecturas históricas `GetPage(page_id, read_lsn)` y recibe *page deltas* / `AppendWal(page_id, payload)` de nodos *compute*.
   - `ComputeNode`: nodo stateless con caché LRU de páginas en memoria (`page_cache_hits` / `page_cache_misses`) que se conecta por TCP al `PageServer`; al morir o reiniciarse un `ComputeNode`, un **segundo `ComputeNode` nuevo** lee inmediatamente el estado exacto y actualizado desde el `PageServer` sin perder ninguna escritura confirmada.
2. **Driver Cliente con Connection Pooling y Prepared Statements (`crates/michi-sql/src/driver.rs`)**:
   - `ConnectionPool`: pool thread-safe de conexiones TCP `PgAuthClient` reutilizables (`max_size`, préstamo automático por RAII `PooledConn`, estadísticas de `pool_hits` vs `pool_misses`).
   - `PreparedStatement`: sustitución segura de parámetros posicionales (`$1`, `$2`, ...) con escapado estricto de comillas simples anti-SQL-injection.

## 2. Diseño detallado

- **PageServer + ComputeNode (`disagg.rs`)**:
  - Protocolo binario compacto por TCP con CRC32C: `PutPage`, `GetPage(page_id, at_lsn)`, `LatestLsn`, `PageCount`.
  - Caché LRU acotada en el `ComputeNode` para demostrar hits locales y recuperación instantánea tras failover a un compute nuevo.
- **ConnectionPool + PreparedStatement (`driver.rs`)**:
  - `ConnectionPool::new(addr, user, password, max_size)` con cola `VecDeque<PgAuthClient>` protegida por `Mutex`.
  - `PreparedStatement::bind(&["ada", "o'connor"])` escapando `'` → `''` para impedir inyección SQL.
  - Verificación multi-hilo: 8 workers compartiendo un pool de 3 conexiones contra un servidor `michi serve` real (comprobando `pool_hits > 0`, `connections_created <= 3` y cero inyecciones).

## 3. Criterios de aceptación verificables

- Tests unitarios: failover stateless entre `ComputeNode A` → `ComputeNode B` sobre `PageServer` TCP real con `GetPage(at_lsn)` histórico, caché hits/misses, y `ConnectionPool` con 8 workers / 3 conexiones + `PreparedStatement` anti-inyección contra `michi serve`.
- **Comando de demostración**: `michi disagg --seed 42` con `page_server_lsn=... compute_failover_ok=true cache_hits=... pool_hits=... pool_conns<=3 sqli_blocked=true status: OK`.

## 4. Fuera de alcance

- Soak & chaos operativo multi-proceso + cierre de release `v2.0.0` (→ **S32**).
