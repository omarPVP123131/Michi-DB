# Changelog

Todos los hitos relevantes de **Michi DB** ordenados por slice y versión.

## [Unreleased]

- Documentación completa en `README.md` y `docs/`, licencias duales `MIT OR Apache-2.0`, `CONTRIBUTING.md`, `SECURITY.md` y CI de GitHub Actions.
- **RFC-0005** propuesto para **S17** (`michi-shard`: sharding por rango/hash, split/merge y rebalanceo online).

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
