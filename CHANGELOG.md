# Changelog

Todos los hitos relevantes de **Michi DB** ordenados por slice y versión.

## [v2.1.0] — 2026-12-16 (Ciclo H completo · S33–S36 · 16 crates · 172 tests · 37 checks CI)

- **S36 (RFC-0024 / `MICHI-036`)**: comando `michi bench report --seed 42` y write-up público `docs/benchmarks.md` (~116k ops/s LSM, 11,3x JIT, 4,34x RMI, HNSW recall@5 1.000, 0 pérdidas en soak).
- **S35 (RFC-0023 / `MICHI-035`)**: primitivas **HMAC-SHA-256** (RFC 4231), **PBKDF2-HMAC-SHA-256**, autenticación mutua **SCRAM-SHA-256 (RFC 5802 / SASL pgwire)** y control de acceso **RBAC** (`Admin`/`Writer`/`Reader`) integrados en `michi serve` (`michi auth --seed 42`).
- **S34 (RFC-0022 / `MICHI-034`)**: clúster HA de 3 nodos Raft cifrados (`ChaCha20-Poly1305` + `WalRaftStore`) bajo gateway TCP Postgres v3 con failover automático de líder en vuelo, 0 pérdidas y linealizabilidad (`michi ha --seed 42`).
- **S33 (RFC-0021 / `MICHI-033`)**: `DurableRelDb` (SQL relacional `CREATE TABLE`/`INSERT`/`UPDATE`/`JOIN`/`GROUP BY` sobre WAL CRC32C con `fsync` y replay) conectado directamente a `michi serve` (`michi serve --rel-selftest --seed 42`).

## [v2.0.0] — 2026-12-16 (Ciclos E, F y G completos · S17–S32 · 16 crates · 169 tests)

- **S32 (RFC-0020)**: suite operativa `michi soak --seed 42 --rounds 5 --workers 4` (*rolling restarts* multi-worker sobre `michi serve` con 0 pérdidas y verificación linealizable), CI completo en `.github/workflows/ci.yml` (33 checks E2E + `-D warnings` + gate 0 dependencias) y `.github/workflows/release.yml` (auto-tag/release con artefactos y `SHA256SUMS.txt`).
- **S31 (RFC-0019)**: almacenamiento desagregado (`PageServer` TCP durable + `ComputeNode` stateless con caché LRU y failover + lecturas históricas por LSN) y driver cliente con `ConnectionPool` + `PreparedStatement` anti-SQLi (`michi disagg`).
- **S30 (RFC-0018)**: servidor unificado persistente **`michi serve`** (TCP multi-cliente Postgres v3 con autenticación en tiempo constante, sesiones SSI independientes sobre WAL durable y endpoints HTTP `/health` + `/metrics`).
- **S29 (RFC-0017)**: biblioteca embebida C-ABI `crates/michi-embed` (`staticlib`) + `include/michi.h` verificada con `examples/c_client.c` compilado con `gcc` (`michi embed`) + especificación formal pública `docs/disk-format-spec.md` (`MCHI`, `MSST`, `MMAN`, `MNET`, `MENC`).
- **S28 (RFC-0016)**: índice aprendido **RMI** de 2 niveles en `michi-storage` con cotas exactas `[min_err, max_err]` y reducción de **4,34x** en comparaciones sobre 50.000 claves (`michi rmi`).
- **S27 (RFC-0015)**: consenso sin líder **EPaxos** en `michi-raft` con *fast-path* 1-RTT, *slow-path* 2-RTT, resolución determinista de ciclos por **Tarjan SCC** y recuperación *Explicit Prepare* (`michi epaxos`).
- **S26 (RFC-0014)**: crate `michi-nostd` (`#![no_std]`, solo `core`), allocator `mmap` con free-list por clases de tamaño, syscalls crudos x86-64, binario estático ELF de 25 KB sin `libc` (`ldd` → `not a dynamic executable`) y verificación linealizable con el mismo oráculo `michi-verify` de S2 (`michi nostd --seed 42`).
- **S25 (RFC-0013)**: model checker con reducción de orden parcial (POR, 96,2% de poda) sobre spec TLA+-like (`RaftElectionSpec`), fuzzer guiado por cobertura + minimización + replay, `michi doctor`, `michi ui --snapshot`, métricas (`p50`/`p95`/`p99`) y tracing distribuido.
- **S24 (RFC-0012)**: SHA-256 (FIPS 180-4), cifrado en reposo ChaCha20-Poly1305 con rotación KEK/DEK, deduplicación por contenido con CDC (`xxhash64`), snapshots incrementales, PITR exacto por LSN, `Scrubber` de *bit-rot* y `TamperEvidentChain` (`michi security --seed 42`).
- **S23 (RFC-0011)**: motor columnar HTAP sincronizado desde `Lsm`, compresores propios Elias-Fano / LZ4-like / Dictionary+RLE e índices invertido BM25, R-tree 2D y HNSW vectorial (`michi htap --seed 42`).
- **S22 (RFC-0010)**: crate `michi-codegen` — compilador JIT x86-64 propio con W^X (`mmap`/`mprotect`), register allocation + spilling y verificación diferencial de 100k expresiones (~12x speedup, `michi jit --seed 42`).
- **S20–S21 (RFC-0008..0009)**: SQL relacional completo (`Decimal` exacto, catálogo, migraciones, `JOIN`, `GROUP BY`, CTEs, *window functions*, UDFs), optimizador por costos (HyperLogLog + histogramas), motor vectorizado `ColumnBatch`, `EXPLAIN (ANALYZE, TRACE)`, Postgres v3 wire protocol, CSV RFC 4180 y benchmarks YCSB/TPC-C.
- **S17–S19 (RFC-0005..0007)**: crate `michi-shard` — sharding rango/hash, split/merge, rebalanceo BFS, HLC, Percolator 2PC, GSI, quórums flexibles, geo-particionamiento, *follower reads*, CRDTs (`PnCounter`/`LwwRegister`) y `EscrowQuota`.

## [v1.0.0] — 2026-12-15 (Ciclo D completo)

- **S16 (RFC-0004)**: cifrado autenticado **ChaCha20-Poly1305 (RFC 8439)** propio + rotación de claves (`KeyRing`) en `TcpNetwork`, descubrimiento **Gossip SWIM** sin DNS, detector **Phi-Accrual**, **Merkle anti-entropy**, *hinted handoff*, *read repair* y comando `michi chaos` sobre clúster TCP real + `WalRaftStore`.
- **S15 (RFC-0003)**: **Joint Consensus** (`C_old → C_old,new → C_new`), membership dinámico (escala 3→5 y reducción 5→3 con *self-removal* del líder), **Learners** y **Witnesses** (`michi raft --membership`).
- **S14 (RFC-0002)**: simulador determinista de caos Raft multi-semilla (`michi raft --chaos`, 1.000 semillas / 350.000 ticks / 0 violaciones), barrera *no-op* Raft §8 y *read leases* anclados a ronda.
- **S13 (RFC-0001)**: crate `michi-raft` con los 6 RPCs binarios, `MemoryRaftStore`, `WalRaftStore`, `InstallSnapshot`, `ReadIndex`/leases y verificador de las 5 invariantes de seguridad.
- **S12**: crate `michi-net` con protocolo wire `MNET` v1, `FrameDecoder` incremental, `FlowController` por créditos, `TcpNetwork` real y `RealClock`/`RealStorage`/`Consensus` en `michi-traits`.

## Ciclo C — Transacciones y primera superficie visible

- **S11**: crate `michi-sql` con lexer con *spans*, resaltado ANSI, parser, planificador (`IndexPointLookup`/`RangeScan`/`FullScan`), `EXPLAIN` y REPL `michi shell`.
- **S10**: oráculo exacto de serializabilidad en `michi-verify` y contraste formal SI vs SSI en 200 historias concurrentes aleatorias (`michi txn --verify`).
- **S9**: **SSI** con detección de *rw-anticonflicts*, `LockManager` + *wait-for graph* para deadlocks, consultas `AS OF` y GC MVCC (`michi txn --ssi`).
- **S8**: crate `michi-txn` con `Tso` lock-free, `MvccStore` y **Snapshot Isolation** durable sobre WAL (`michi txn`).

## [v0.1.0] — 2026-12-15 (Ciclos A y B completos)

- **S7**: inyección de fallas thread-local en syscalls crudos, `michi bench crash --seed 42` (10.000 kills, 0 pérdidas, 0 lecturas corruptas) y suite de 200 pruebas de corrupción.
- **S6**: Bloom filters (`xxhash64`), SSTables por bloques con CRC32C e índice *sparse*, `MANIFEST` atómico, flush y *leveled compaction* (`michi lsm`).
- **S5**: WAL con CRC32C en header+payload, `ftruncate` para colas partidas, *group commit* líder-seguidor, SkipList en arena, MemTable y `Engine` durable (`michi storage`).
- **S4**: crate `michi-wal` con CRC32C/xxHash64 propios, varint, formato versionado `MCHI` v1 + golden, bitpacking SSE2 y syscalls crudos x86-64 vía `asm!` (`michi wal`).
- **S1–S3**: workspace multi-crate, `Pcg32`, traits `Clock`/`Network`/`Storage`, event loop determinista (`michi sim`), oráculo de linealizabilidad, property runner, 4 mutantes y golden files (`michi verify`).
