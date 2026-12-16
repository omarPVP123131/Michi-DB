# Referencia de CLI y SQL (`michi`)

Todo el proyecto compila a un único binario: `michi` (`cargo run --release -p michi-cli --bin michi -- <subcomando>`).

## Subcomandos

| Comando | Descripción | Flags principales |
|---|---|---|
| `michi sim` | Simulador determinista base (`Clock`/`Network`/`Storage`) | `--seed <u64>` `--steps <u64>` `--nodes <u64>` |
| `michi verify` | Property runner de linealizabilidad + 4 mutantes | `--seed <u64>` `--cases <u64>` `--render` `--report` `--demo` |
| `michi wal` | Selftest de syscalls crudos `asm!`, `fsync`, `mmap` y SSE2 | `--render` (regenera golden `format-v1.txt`) |
| `michi storage` | WAL + group commit + SkipList/MemTable + replay con cola partida | `--seed <u64>` `--ops <u64>` |
| `michi lsm` | Árbol LSM multinivel (SSTables, Bloom, compaction, reapertura) | `--seed <u64>` `--ops <u64>` |
| `michi bench` | `crash`: 10.000 kills + 200 bit-flips · `sql`: optimizador, vectorizado, CSV, YCSB y TPC-C | `crash\|sql` `--seed <u64>` `--kills <u64>` |
| `michi txn` | Suite SI durable con invariante de transferencias | `--seed <u64>` `--txns <u64>` |
| `michi txn --ssi` | Suite SSI (write skew, RO anomaly, deadlocks, `AS OF`, GC) | `--seed <u64>` `--txns <u64>` |
| `michi txn --verify` | Contraste formal SI vs SSI en historias concurrentes aleatorias | `--seed <u64>` `--cases <u64>` |
| `michi shell` | REPL SQL interactivo, SQL fino y SQL relacional completo (`Decimal`, `JOIN`, CTE, windows, UDFs) | `--db <path>` `--eval "<sql>"` `--demo` `--sql-full` |
| `michi net` | Selftest TCP real (`MNET` v1, flow control, particiones, traits reales) | — |
| `michi raft` | Clúster Raft de 5 nodos (failover, snapshot, leases, ReadIndex, WAL) | `--seed <u64>` |
| `michi raft --chaos` | Simulador determinista de caos Raft multi-semilla | `--seed <u64>` `--seeds <u64>` |
| `michi raft --membership` | Joint Consensus (`3→5→3`), Learners, Witnesses y self-removal | `--seed <u64>` |
| `michi chaos` | Clúster real TCP + `WalRaftStore` + ChaCha20-Poly1305 + Gossip + anti-entropy | `--nodes <u64>` `--seed <u64>` |
| `michi shard` | Sharding rango/hash, split/merge, rebalanceo, 2PC/Percolator/HLC/GSI y geo/CRDTs/Escrow | `--seed <u64>` `--ops <u64>` `--txns` `--geo` |
| `michi jit` | Compilador JIT x86-64 propio (W^X) + verificación diferencial de 100k expresiones | `--seed <u64>` `--exprs <u64>` |
| `michi htap` | Motor columnar HTAP (Elias-Fano, LZ4-like, Dictionary+RLE) + índices BM25, R-tree 2D y HNSW | `--seed <u64>` |
| `michi security` | Cifrado en reposo (KEK/DEK), CDC SHA-256, snapshots incrementales, PITR, scrub y tamper-evident chain | `--seed <u64>` |
| `michi doctor` | Diagnóstico integral: syscalls, SSE2, JIT, model checker POR (spec TLA+-like) y fuzzer + bug replay | `--seed <u64>` |
| `michi ui` | Tablero ANSI de observabilidad (contadores, gauges, percentiles `p50`/`p95`/`p99` y árbol de trazas) | `--snapshot` `--seed <u64>` |
| `michi nostd` | Motor `#![no_std]`, compilación de ELF estático sin `libc` (`ldd`), WAL crudo y verificación S2 | `--seed <u64>` |
| `michi epaxos` | Consenso sin líder EPaxos (1-RTT fast-path, 2-RTT slow-path, Tarjan SCC y Explicit Prepare) | `--seed <u64>` |
| `michi rmi` | Índice aprendido RMI de 2 niveles sobre 50k claves vs búsqueda binaria (3 distribuciones) | `--seed <u64>` |
| `michi embed` | Compila y ejecuta el cliente C real (`examples/c_client.c`) contra `libmichi_embed.a` + verifica spec de disco | `--seed <u64>` |
| `michi serve` | Daemon TCP multi-cliente Postgres v3 (SSI + SQL relacional durable + SCRAM/RBAC) y HTTP `/health` + `/metrics` | `--selftest` `--rel-selftest` `--db <path>` `--listen <addr>` `--http <addr>` `--password <pw>` |
| `michi disagg` | PageServer TCP durable + failover stateless de ComputeNodes + ConnectionPool y PreparedStatement anti-SQLi | `--seed <u64>` |
| `michi soak` | Suite operativa de *rolling restarts* multi-worker sobre `michi serve` (0 pérdidas + linealizabilidad S2) | `--seed <u64>` `--rounds <u64>` `--workers <u64>` |
| `michi ha` | Clúster HA de 3 nodos Raft cifrados bajo gateway Postgres v3 con kill de líder, failover automático y 0 pérdidas | `--seed <u64>` |
| `michi auth` | Verificación de HMAC-SHA-256, PBKDF2, SCRAM-SHA-256 (RFC 5802) y RBAC (`Admin`/`Writer`/`Reader`) sobre TCP | `--seed <u64>` |
| `michi bench report` | Reporte Markdown reproducible de todos los benchmarks (LSM, JIT, HTAP, RMI, YCSB/TPC-C y soak) | `--seed <u64>` |

## Gramática SQL soportada (`michi shell`)

```sql
-- Escritura y borrado (autocommit o dentro de BEGIN..COMMIT)
PUT 'user:1' 'ada';
PUT 'user:2' = 'grace';
DELETE 'user:2';

-- Lectura puntual (actual o histórica AS OF)
GET 'user:1';
GET 'user:1' AS OF 4;

-- Consultas con proyección, filtros booleanos, orden y límite
SELECT * FROM kv;
SELECT key, value FROM kv
  WHERE key LIKE 'user:%' AND NOT value = 'inactive'
  ORDER BY key DESC
  LIMIT 10;

-- Consultas históricas sobre todo el espacio de claves
SELECT * FROM kv AS OF 4 WHERE key >= 'a' AND key < 'z';

-- Plan físico (muestra pushdown a IndexPointLookup, RangeScan o FullScan)
EXPLAIN SELECT * FROM kv WHERE key = 'user:1';
EXPLAIN SELECT key, value FROM kv WHERE key LIKE 'user:%' ORDER BY key DESC LIMIT 2;

-- Control transaccional (SSI) y mantenimiento
BEGIN;
PUT 'acct:a' '900';
PUT 'acct:b' '1100';
COMMIT;       -- o ROLLBACK;

GC;           -- recolecta versiones MVCC sombreadas respetando watermarks activos
STATS;        -- métricas de commits, abortos SSI y versiones vivas
```

Comandos meta del REPL: `.help`, `.highlight <sql>`, `.exit` / `.quit`.
