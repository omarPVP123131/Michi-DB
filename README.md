# Michi DB

Base de datos transaccional distribuida escrita completamente desde cero en **Rust**, con **cero dependencias externas** (`core`/`std` únicamente) y verificación determinista de correctitud antes de cada capa.

> **Norte:** matar nodos al azar, partir la red, corromper discos y desincronizar relojes sin que ninguna transacción confirmada se pierda, se duplique ni se lea en un estado imposible (*linearizabilidad + serializabilidad + durabilidad*).

---

## ¿Qué es y para qué sirve?

**Michi DB** es un motor de base de datos distribuida de un solo binario (`michi`) que implementa de punta a punta cada subsistema que normalmente se delega a librerías de terceros:

- **Almacenamiento durable**: WAL con CRC32C en header + payload, *group commit* líder-seguidor, syscalls crudos x86-64 vía `asm!` (`openat`/`write`/`fsync`/`ftruncate`/`mmap`), bitpacking con SSE2, SkipList en arena, MemTable, SSTables por bloques con índice *sparse*, filtros Bloom (`xxhash64`) y *leveled compaction* con purga de tombstones.
- **Transacciones ACID**: Timestamp Oracle lock-free, MVCC multiversión, **Snapshot Isolation (SI)** y **Serializable Snapshot Isolation (SSI)** con detección de estructuras peligrosas *rw-anticonflict* (bloqueando *write skew* y la anomalía *read-only* de Fekete), gestor de locks con *wait-for graph* para detección de deadlocks, consultas históricas `AS OF` y GC de versiones respetando watermarks activos.
- **Consenso y clúster real**: motor **Raft** orientado a eventos con estado persistente en WAL (`WalRaftStore`), *snapshots*, barrera *no-op* (§8), `ReadIndex` + *read leases* anclados a ronda, **Joint Consensus** (`C_old → C_old,new → C_new`), *Learners* y *Witnesses*.
- **Red y seguridad propia**: protocolo *wire* `MNET` v1 con doble CRC32C y *flow control* por créditos, cifrado autenticado **ChaCha20-Poly1305 (RFC 8439)** propio con rotación de claves (`KeyRing`), descubrimiento por **Gossip SWIM** sin DNS, detector de fallas **Phi-Accrual**, **Merkle anti-entropy**, *hinted handoff* y *read repair*.
- **SQL y REPL**: lexer con *spans*, parser, planificador con pushdown (`IndexPointLookup`, `RangeScan`, `FullScan`), `EXPLAIN`, diagnósticos estilo `rustc` y shell interactivo `michi shell` con resaltado ANSI.
- **Verificación formal y caos**: oráculo de linealizabilidad (*Wing & Gong* + minimización), oráculo exacto de serializabilidad, *mutation testing*, *golden files*, inyección de fallas en syscalls y simulador determinista de caos multi-semilla.

---

## Estado del proyecto y transparencia

**Michi DB** es un proyecto de ingeniería e investigación activa en desarrollo acelerado (no un motor listo para producción).

- **Qué significan los tags (`v0.1.0`, `v1.0.0`)**: marcan hitos internos del [`ROADMAP.md`](ROADMAP.md) (Ciclo B: nodo durable LSM; Ciclo D: primer clúster Raft cifrado sobre TCP), no estabilidad de producción ni auditoría externa.
- **Cómo se construye**: el desarrollo combina diseño dirigido por **RFCs (`rfcs/`)**, asistencia de IA para acelerar implementación e iteración, y verificación automatizada por oráculos deterministas. Ningún módulo se acepta sin `cargo test` en verde, cero dependencias externas y un comando reproducible por semilla (`--seed`).
- **Qué está verificado hoy**:
  - 0 crates externos (`cargo tree`), **167 tests automatizados** en **16 crates** y compilación sin warnings.
  - Oráculos ejecutables de linealizabilidad, serializabilidad (SI vs SSI), model checker con reducción de orden parcial (POR, 96,2% de poda), fuzzer guiado por cobertura + replay, 5 invariantes de Raft, inyección de fallas en syscalls, 2PC/Percolator con crash recovery, compilador JIT x86-64 (100k expresiones), motor columnar HTAP con índices especializados, cifrado/CDC/PITR/scrub en reposo, binario estático `#![no_std]` sin `libc` (25 KB, `ldd` → `not a dynamic executable`) y vectores oficiales RFC 8439 + FIPS 180-4.
- **Limitaciones honestas actuales**:
  - Las pruebas de clúster real corren en *loopback* sobre una sola máquina (sin despliegue multi-host físico ni *soak tests* de días).
  - La criptografía propia (`ChaCha20-Poly1305` y `SHA-256`) cumple vectores oficiales RFC 8439 / NIST FIPS 180-4 pero **no** ha pasado auditoría criptográfica independiente (ver [`SECURITY.md`](SECURITY.md)).
  - El roadmap S1–S26 (Ciclos A–F) está cerrado; las extensiones de largo alcance viven en **Ciclo G** (`ROADMAP.md`).

---

## Evidencia verificada (S1–S26 · Ciclos A–F completos)

| Prueba | Comando | Resultado verificado |
|---|---|---|
| Suite completa | `cargo test` | **167 tests verdes**, 16 crates, 0 warnings, 0 crates externos |
| Crash & corrupción (10.000 kills) | `michi bench crash --seed 42` | **0 pérdidas, 0 lecturas corruptas**, 200/200 bit-flips detectados |
| Contraste formal SI vs SSI | `michi txn --verify --seed 42 --cases 200` | SI: **50 violaciones** (ce=2) · SSI: **0 violaciones** |
| Caos Raft (1.000 semillas) | `michi raft --chaos --seed 42 --seeds 1000` | **350.000 ticks**, 831k RPCs, **0 violaciones**, 1000/1000 linealizable |
| Clúster TCP real cifrado | `michi chaos --nodes 3 --seed 42` | **0 violaciones**, linealizable, rotación de claves, kill + partición |
| JIT x86-64 propio (W^X) | `michi jit --seed 42 --exprs 100000` | **0 discrepancias**, 9 spills, **~12x speedup**, `wx_enforced=true` |
| Motor columnar HTAP + índices | `michi htap --seed 42` | Elias-Fano 2,8x · Dict 99,3x · LZ 19,7x · R-tree 0 errores · HNSW recall@5 **1.000** |
| Seguridad, CDC, PITR y scrub | `michi security --seed 42` | SHA-256 NIST · rotación KEK/DEK · dedup 2,61x · PITR 5/5 · bit-rot 3/3 · tamper 3/3 |
| Model checker POR + fuzzer | `michi doctor --seed 42` | **96,2% reducción POR** (7.614 → 288) · mutante atrapado · bug minimizado y replayed |
| Binario estático `#![no_std]` | `michi nostd --seed 42` | ELF **25 KB** sin `libc` (`not a dynamic executable`) · **linealizable** por S2 |

---

## Inicio rápido

Requiere únicamente un toolchain de Rust (`rustc` ≥ 1.63 / `cargo`, Linux x86-64 para syscalls crudos y SSE2; resto de plataformas usa *fallback*).

```bash
git clone git@github.com:omarPVP123131/Michi-DB.git
cd Michi-DB

# Ejecutar toda la suite de verificación (0 dependencias externas)
cargo test

# Compilar el único binario optimizado
cargo build --release
```

### Comandos principales

```bash
# Shell SQL interactivo sobre un WAL durable (SSI + MVCC)
./target/release/michi shell --db /tmp/michi.wal

# Demo completa de SQL, EXPLAIN, AS OF y persistencia
./target/release/michi shell --demo

# Clúster real TCP cifrado (ChaCha20-Poly1305 + Gossip + Raft + WAL) bajo caos
./target/release/michi chaos --nodes 3 --seed 42

# 10.000 kills con inyección de fallas por syscall y 200 pruebas de corrupción
./target/release/michi bench crash --seed 42

# 200 semillas de simulador determinista de caos Raft (70.000 ticks)
./target/release/michi raft --chaos --seed 42 --seeds 200

# Joint Consensus (3→5→3 nodos, Learners, Witnesses y self-removal de líder)
./target/release/michi raft --membership --seed 42

# Verificación formal SI vs SSI en 200 historias concurrentes aleatorias
./target/release/michi txn --verify --seed 42 --cases 200

# Oráculo de linealizabilidad + property runner + 4 mutantes
./target/release/michi verify --seed 42
```

---

## Arquitectura del workspace

Workspace de Cargo con **un único binario** (`michi-cli` → `michi`) y crates biblioteca con grafo estrictamente acíclico:

```text
michi-core          (sin dependencias)
michi-rng           (sin dependencias)
michi-wal           (sin dependencias)
michi-traits        → michi-core
michi-verify        → michi-core, michi-rng
michi-sim           → michi-core, michi-rng, michi-traits
michi-storage       → michi-rng, michi-wal
michi-txn           → michi-rng, michi-wal, michi-verify
michi-sql           → michi-txn, michi-rng, michi-wal
michi-net           → michi-core, michi-rng, michi-traits, michi-wal
michi-raft          → michi-core, michi-rng, michi-traits, michi-wal, michi-verify
michi-shard         → michi-core, michi-rng, michi-wal
michi-codegen       → michi-rng
michi-nostd         (sin dependencias · #![no_std])
michi-cli           → [único binario: michi]
```

| Crate | Responsabilidad |
|---|---|
| `michi-core` | Tipos base (`NodeId`, `Tick`, `Delivery`), acumulador `Digest` FNV-1a |
| `michi-rng` | PRNG determinista `Pcg32` con `fork()` por subsistema |
| `michi-traits` | Traits `Clock`, `Network`, `Storage`, `Consensus` + implementaciones simuladas y reales |
| `michi-sim` | Event loop determinista ordenado por `(at, seq)` |
| `michi-verify` | Oráculo de linealizabilidad, oráculo de serializabilidad, property runner, mutantes y golden files |
| `michi-wal` | CRC32C, xxHash64, varint, frames versionados, bitpacking SSE2, syscalls crudos `asm!`, WAL + group commit |
| `michi-storage` | SkipList en arena, MemTable, Bloom, SSTables, LSM, motor columnar HTAP (Elias-Fano/LZ/Dict) e índices BM25/R-tree/HNSW |
| `michi-txn` | TSO lock-free, MVCC, SI, SSI, `LockManager` + *wait-for graph*, `AS OF`, GC y verificador concurrente |
| `michi-sql` | Lexer con *spans*, parser, planificador (`IndexPointLookup`/`RangeScan`/`FullScan`), `EXPLAIN`, resaltado ANSI |
| `michi-net` | Protocolo `MNET` v1, flow control, ChaCha20-Poly1305 + `KeyRing`, Gossip SWIM, Phi-Accrual, Merkle, `TcpNetwork` |
| `michi-raft` | Consenso Raft, `WalRaftStore`, snapshots, `ReadIndex`/leases, Joint Consensus, Learners, Witnesses, chaos sim |
| `michi-shard` | Sharding por rango/hash, split/merge, rebalanceo, HLC, Percolator 2PC, GSI, geo/CRDTs y Escrow |
| `michi-codegen` | Compilador JIT x86-64 propio (System V ABI, W^X `mmap`/`mprotect`, register allocation + spilling) |
| `michi-nostd` | Modo núcleo `#![no_std]` (solo `core`), allocator `mmap` propio, syscalls crudos y ELF estático sin `libc` |
| `michi-cli` | Binario único `michi` y orquestador de clúster real `michi chaos` |

---

## Documentación y gobierno técnico

- **[Índice de documentación (`docs/`)](docs/README.md)**
  - [Arquitectura y filosofía de diseño](docs/architecture.md)
  - [Almacenamiento, WAL, SSTables y syscalls crudos](docs/storage-and-wal.md)
  - [Transacciones: MVCC, SI, SSI, deadlocks, `AS OF` y GC](docs/transactions.md)
  - [Consenso Raft, red `MNET`, ChaCha20-Poly1305 y anti-entropy](docs/consensus-and-network.md)
  - [Verificación formal, oráculos y caos determinista](docs/verification-and-chaos.md)
  - [Referencia completa de CLI y SQL](docs/cli-reference.md)
- **[RFCs (`rfcs/`)](rfcs/0000-template.md)** — Todo subsistema desde S13 sigue un flujo **RFC-first** antes de implementarse.
- **[Roadmap (`ROADMAP.md`)](ROADMAP.md)** y **[Estado actual (`STATUS.md`)](STATUS.md)**
- **[Guía de contribución (`CONTRIBUTING.md`)](CONTRIBUTING.md)** · **[Cambios (`CHANGELOG.md`)](CHANGELOG.md)** · **[Seguridad (`SECURITY.md`)](SECURITY.md)**

---

## Licencia

Licenciado de forma dual, a tu elección, bajo cualquiera de las siguientes:

- **Apache License, Version 2.0** ([`LICENSE-APACHE`](LICENSE-APACHE))
- **MIT License** ([`LICENSE-MIT`](LICENSE-MIT))

Cualquier contribución enviada para incluirse en el proyecto se licenciará de la misma manera (dual `MIT OR Apache-2.0`), salvo indicación explícita en contrario.
