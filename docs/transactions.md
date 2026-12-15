# Transacciones: MVCC, SI, SSI, Deadlocks, `AS OF` y GC

Cubre el crate **`michi-txn`** y el oráculo de serializabilidad de **`michi-verify`** (Ciclo C).

## 1. Timestamp Oracle (`tso.rs`) y MVCC (`mvcc.rs`)

- **`Tso`**: contador atómico `AtomicU64` estrictamente monotónico y libre de locks (`SeqCst`), verificado con 8 hilos concurrentes. Al reabrir desde WAL avanza automáticamente a `max_commit_ts + 1`.
- **`MvccStore`**: almacena por cada clave una cadena ordenada por `commit_ts ASC` de versiones `Put(Vec<u8>)` o `Delete`.
  - Lectura en snapshot `read(key, read_ts)` en `O(log V)` mediante `partition_point(|v| v.commit_ts <= read_ts)`.
  - Escaneos consistentes `scan(read_ts)` y `range(start, end, read_ts)`.

## 2. Commit atómico multi-clave en WAL

Cada transacción con escrituras serializa su conjunto completo `{ txn_id, commit_ts, writes[] }` dentro de **un único registro checksummed del WAL** (`__michi_txn`). Ante un crash con escritura partida, o la transacción entera se reproduce o no aparece ninguna de sus claves — nunca quedan transferencias a medias.

## 3. Snapshot Isolation (SI) vs Serializable Snapshot Isolation (SSI)

### Snapshot Isolation (`IsolationLevel::SnapshotIsolation`)
- **Lecturas repetibles**: cada transacción lee en su `start_ts` fijo.
- **Read-Your-Own-Writes**: las escrituras en buffer local son visibles inmediatamente dentro de la propia transacción.
- **First-Committer-Wins**: si alguna clave en `write_set` tiene `latest_commit_ts > start_ts`, el commit aborta con `TxnError::WriteWriteConflict`.
- **Limitación conocida**: SI permite **write skew** (dos transacciones concurrentes leen claves superpuestas y escriben claves disjuntas) y la **anomalía read-only de Fekete**.

### Serializable Snapshot Isolation (`IsolationLevel::Serializable`)
Implementa el algoritmo de Cahill, Röhm y Fekete (estilo PostgreSQL SSI):

- Registra `read_set` y `write_set` de cada transacción y mantiene metadatos de transacciones recientemente confirmadas (`committed_ssi`), incluyendo **transacciones solo-lectura** (clave para detectar la anomalía *read-only* de Fekete incluso si la transacción solo-lectura confirma antes que el escritor!).
- Detecta aristas de **rw-anticonflicto** (`T1 --rw--> T2` cuando `T1` leyó una clave que una `T2` concurrente sobrescribió) y aborta con `TxnError::SerializationFailure` ante cualquier **estructura peligrosa** de dos aristas consecutivas (`T1 --rw--> T2 --rw--> T3`, incluido el ciclo de 2 transacciones del *write skew*).

Con `michi txn --verify --seed 42 --cases 200`, las mismas 200 historias concurrentes aleatorias producen **50 violaciones de serializabilidad bajo SI** (contraejemplos mínimos de 2 txns) y **0 violaciones bajo SSI**.

## 4. Lock Manager y detección de Deadlocks (`lock.rs`)

- **`LockManager`** soporta locks `Shared` y `Exclusive` por clave y mantiene un **`WaitForGraph`** dirigido (`waiter -> holder`).
- Ante contención, agrega las aristas y corre una búsqueda DFS de 3 colores (`find_cycle`): si hay ciclo (de 2, 3 o más nodos), revierte las aristas pendientes y devuelve `TxnError::Deadlock { cycle }` junto con `select_victim` (transacción más joven).
- Todos los locks se liberan automáticamente en `commit()`, `abort()` y `Drop`.

## 5. Consultas históricas `AS OF` y GC de versiones

- `read_as_of(key, ts)`, `scan_as_of(ts)`, `range_as_of(start, end, ts)` y `begin_as_of(ts)` (transacción solo-lectura que rechaza escrituras con `TxnError::ReadOnly`) permiten *time-travel queries* exactas.
- **`TxnManager::gc()`** calcula automáticamente el *watermark* seguro (`min(active_txns.start_ts)` o `tso.current()` si no hay activas), elimina únicamente versiones estrictamente sombreadas por una versión más nueva `<= watermark`, reclama claves cuya única versión restante es un `Delete` y poda metadatos SSI antiguos. Nunca rompe un snapshot activo.
