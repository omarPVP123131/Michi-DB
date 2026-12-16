# Michi DB

[![CI](https://github.com/omarPVP123131/Michi-DB/actions/workflows/ci.yml/badge.svg)](https://github.com/omarPVP123131/Michi-DB/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/omarPVP123131/Michi-DB?label=release)](https://github.com/omarPVP123131/Michi-DB/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-blue.svg)](LICENSE-APACHE)
[![Zero Dependencies](https://img.shields.io/badge/external%20crates-0-brightgreen.svg)](Cargo.lock)

Base de datos transaccional distribuida escrita completamente desde cero en **Rust**, con **cero dependencias externas** (`core`/`std` únicamente) y verificación determinista de correctitud antes de cada capa.

> **Norte:** matar nodos al azar, partir la red, corromper discos y desincronizar relojes sin que ninguna transacción confirmada se pierda, se duplique ni se lea en un estado imposible (*linearizabilidad + serializabilidad + durabilidad*).

---

## ¿Qué es y para qué sirve?

**Michi DB** es un motor de base de datos distribuida de un solo binario (`michi`) que implementa de punta a punta cada subsistema que normalmente se delega a librerías de terceros:

- **Almacenamiento durable y analítico (HTAP)**: WAL con CRC32C en header + payload, *group commit* líder-seguidor, syscalls crudos x86-64 vía `asm!` (`openat`/`write`/`fsync`/`ftruncate`/`mmap`), bitpacking con SSE2, SkipList en arena, MemTable, Bloom filters (`xxhash64`), SSTables por bloques, *leveled compaction*, motor columnar HTAP (**Elias-Fano**, **LZ4-like**, **Dictionary+RLE**), índices **BM25**, **R-tree 2D**, **HNSW** vectorial e **índice aprendido RMI** (4,34x menos comparaciones), además de cifrado en reposo **KEK/DEK**, **CDC SHA-256**, snapshots incrementales, **PITR**, *scrubber* de *bit-rot* y cadenas *tamper-evident*.
- **Transacciones ACID y distribución**: TSO lock-free, MVCC, **SI** y **SSI** (bloqueando *write skew* y anomalía de Fekete), *wait-for graph*, `AS OF`, GC, sharding por rango/hash con split/merge y rebalanceo, **Percolator 2PC + HLC + GSI**, geo-particionamiento, *follower reads*, CRDTs y *Escrow*.
- **Consenso y red propia**: **Raft** persistente (`WalRaftStore`, snapshots, *no-op* §8, `ReadIndex`/leases, **Joint Consensus**, Learners, Witnesses), **EPaxos** sin líder en 1 RTT con **Tarjan SCC** y *Explicit Prepare*, transporte `MNET` v1, **ChaCha20-Poly1305 (RFC 8439)** con rotación `KeyRing`, **Gossip SWIM**, **Phi-Accrual** y **Merkle anti-entropy**.
- **SQL completo, JIT x86-64 y Servidor unificado**: SQL relacional (`Decimal`, `JOIN`, `GROUP BY`, CTEs, *window functions*, UDFs), optimizador por costos (HLL + histogramas), ejecución vectorizada, **compilador JIT x86-64 propio con W^X**, daemon multi-cliente **`michi serve`** (Postgres v3 wire protocol con auth + SSI durable + HTTP `/health` y `/metrics`), almacenamiento desagregado (`PageServer`/`ComputeNode`), driver con `ConnectionPool` + `PreparedStatement` anti-SQLi y biblioteca embebida **C-ABI (`include/michi.h`)**.
- **Verificación formal, caos y `#![no_std]`**: oráculo de linealizabilidad (*Wing & Gong*), serializabilidad exacta, **model checker POR** sobre spec TLA+-like (96,2% de reducción), fuzzer guiado por cobertura con replay, `michi doctor`, `michi ui`, `michi soak` con *rolling restarts* y binario estático **`#![no_std]` de 25 KB sin `libc`** (`ldd` → `not a dynamic executable`).

---

## Estado del proyecto y transparencia

**Michi DB** es un motor de base de datos escrito desde cero en desarrollo continuo, verificado por CI automatizado (33 suites end-to-end en GitHub Actions).

- **Qué significan los tags (`v0.1.0`, `v1.0.0`, `v2.0.0`)**: marcan hitos cerrados del [`ROADMAP.md`](ROADMAP.md) (`v0.1.0` = Ciclo B LSM durable; `v1.0.0` = Ciclo D clúster Raft cifrado TCP; **`v2.0.0`** = Ciclos E, F y G completos, S1–S32, incluyendo `michi serve`, C-ABI embebido, almacenamiento desagregado y CI/CD completo).
- **Cómo se construye**: diseño dirigido por **RFCs (`rfcs/0001..0020`)**, asistencia de IA para iteración rápida y verificación estricta con `RUSTFLAGS="-D warnings"`, cero dependencias externas y comandos reproducibles por semilla (`--seed`).
- **Qué está verificado hoy en CI (`.github/workflows/ci.yml` y `release.yml`)**:
  - 0 crates externos (`cargo tree` / `Cargo.lock`), **172 tests automatizados** en **16 crates** y **37/37 comandos E2E** con `status: OK` en `ubuntu-latest`.
  - Oráculos ejecutables de linealizabilidad, serializabilidad (SI vs SSI), model checker POR (96,2% de poda), fuzzer guiado por cobertura + replay, 5 invariantes de Raft, EPaxos 1-RTT + Tarjan SCC, clúster HA Raft cifrado bajo pgwire con kill de líder, SCRAM-SHA-256 (RFC 5802) + RBAC, SQL relacional persistente en `michi serve`, inyección de fallas en syscalls, 2PC/Percolator, JIT x86-64 (100k expresiones), HTAP + BM25/R-tree/HNSW/RMI, cifrado/CDC/PITR/scrub en reposo, C-ABI compilado con `gcc`, `michi soak` (0 pérdidas tras 5 *rolling restarts*), ELF `#![no_std]` de 25 KB y vectores oficiales RFC 8439 + FIPS 180-4 + RFC 4231.
- **Limitaciones honestas antes de producción crítica**:
  - Las pruebas de clúster y soak corren en *loopback* sobre una sola máquina (sin despliegue multi-host físico de larga duración).
  - La criptografía propia (`ChaCha20-Poly1305` y `SHA-256`) cumple vectores oficiales RFC 8439 / NIST FIPS 180-4, pero **no** ha pasado auditoría criptográfica independiente por terceros (ver [`SECURITY.md`](SECURITY.md)).

---

## Evidencia verificada (`v2.1.0` · S1–S36 · Ciclos A–H completos)

| Prueba | Comando | Resultado verificado |
|---|---|---|
| Suite completa + CI | `cargo test --workspace` | **172 tests verdes**, 16 crates, 37 checks E2E en CI, 0 crates externos |
| Crash & corrupción (10.000 kills) | `michi bench crash --seed 42` | **0 pérdidas, 0 lecturas corruptas**, 200/200 bit-flips detectados |
| Contraste formal SI vs SSI | `michi txn --verify --seed 42 --cases 200` | SI: **50 violaciones** (ce=2) · SSI: **0 violaciones** |
| Caos Raft (1.000 semillas) | `michi raft --chaos --seed 42 --seeds 1000` | **350.000 ticks**, 831k RPCs, **0 violaciones**, 1000/1000 linealizable |
| Clúster TCP real cifrado | `michi chaos --nodes 3 --seed 42` | **0 violaciones**, linealizable, rotación de claves, kill + partición |
| EPaxos 1-RTT sin líder | `michi epaxos --seed 42` | 5 réplicas · 38 commits 1-RTT · 16 2-RTT · 38 ciclos SCC · linealizable |
| JIT x86-64 propio (W^X) | `michi jit --seed 42 --exprs 100000` | **0 discrepancias**, 9 spills, **~12–15x speedup**, `wx_enforced=true` |
| Motor columnar HTAP + índices | `michi htap --seed 42` | Elias-Fano 2,8x · Dict 99,3x · LZ 19,7x · R-tree 0 errores · HNSW recall@5 **1.000** |
| Índices aprendidos (RMI) | `michi rmi --seed 42` | 50k claves · **0 errores** · **4,34x menos comparaciones** (15,01 → 3,46) |
| Seguridad, CDC, PITR y scrub | `michi security --seed 42` | SHA-256 NIST · rotación KEK/DEK · dedup 2,61x · PITR 5/5 · bit-rot 3/3 · tamper 3/3 |
| Model checker POR + fuzzer | `michi doctor --seed 42` | **96,2% reducción POR** (7.614 → 288) · mutante atrapado · bug minimizado y replayed |
| Binario estático `#![no_std]` | `michi nostd --seed 42` | ELF **25 KB** sin `libc` (`not a dynamic executable`) · **linealizable** por S2 |
| Modo embebido C-ABI | `michi embed --seed 42` | `libmichi_embed.a` + `include/michi.h` verificado con cliente C real (`gcc`) + 5 specs |
| Daemon unificado `michi serve` | `michi serve --selftest --seed 42` | 4 clientes pgwire + auth + rollback + persistencia tras reinicio + `/health` & `/metrics` |
| Almacenamiento desagregado | `michi disagg --seed 42` | `PageServer` durable + failover stateless + `ConnectionPool` (3 conns) + anti-SQLi |
| Soak & Rolling Restarts | `michi soak --seed 42 --rounds 5 --workers 4` | 5 reinicios · **0 pérdidas, 0 corruptos, 0 fugas rollback**, **linealizable** |
| SQL relacional persistente (`michi serve`) | `michi serve --rel-selftest --seed 42` | `CREATE TABLE`/`INSERT`/`UPDATE`/`JOIN`/`GROUP BY` sobre WAL tras reinicio |
| Clúster HA Raft cifrado + PgWire | `michi ha --seed 42` | 3 nodos TCP ChaCha20-Poly1305 · kill de líder · failover automático · **0 pérdidas** |
| Seguridad SCRAM-SHA-256 + RBAC | `michi auth --seed 42` | RFC 4231/5802 mutuo + roles `Admin`/`Writer`/`Reader` sobre TCP pgwire |
| Benchmarks reproducibles | `michi bench report --seed 42` | **~116k ops/s LSM**, **11,3x JIT**, **4,34x RMI**, **HNSW 1.000** (`docs/benchmarks.md`) |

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
michi-sql           → michi-txn, michi-rng, michi-verify, michi-wal
michi-net           → michi-core, michi-rng, michi-traits, michi-wal
michi-raft          → michi-core, michi-rng, michi-traits, michi-wal, michi-verify
michi-shard         → michi-core, michi-rng, michi-wal
michi-codegen       → michi-rng
michi-nostd         (sin dependencias · #![no_std])
michi-embed         → michi-storage   [staticlib C-ABI · include/michi.h]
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
| `michi-embed` | Biblioteca embebida C-ABI (`libmichi_embed.a` + `include/michi.h`) sobre `Lsm` durable |
| `michi-cli` | Binario único `michi`, daemon `michi serve` y suites de caos/soak |

---

## Documentación y gobierno técnico

- **[Índice de documentación (`docs/`)](docs/README.md)**
  - [Arquitectura y filosofía de diseño](docs/architecture.md)
  - [Almacenamiento, WAL, SSTables y syscalls crudos](docs/storage-and-wal.md)
  - [Transacciones: MVCC, SI, SSI, deadlocks, `AS OF` y GC](docs/transactions.md)
  - [Consenso Raft, red `MNET`, ChaCha20-Poly1305 y anti-entropy](docs/consensus-and-network.md)
  - [Verificación formal, oráculos y caos determinista](docs/verification-and-chaos.md)
  - [Referencia completa de CLI y SQL](docs/cli-reference.md)
  - [Especificación formal de formatos en disco y red (`MCHI`/`MSST`/`MMAN`/`MNET`/`MENC`)](docs/disk-format-spec.md)
  - [Benchmarks reproducibles y metodología (`docs/benchmarks.md`)](docs/benchmarks.md) · [Tickets Ciclo H (`ISSUES.md`)](ISSUES.md)
- **[CI/CD (GitHub Actions)](.github/workflows/ci.yml)** — Matriz completa de 33 checks + workflow de release automático [`.github/workflows/release.yml`](.github/workflows/release.yml).
- **[RFCs (`rfcs/`)](rfcs/0000-template.md)** — Todo subsistema desde S13 sigue un flujo **RFC-first** antes de implementarse.
- **[Roadmap (`ROADMAP.md`)](ROADMAP.md)** y **[Estado actual (`STATUS.md`)](STATUS.md)**
- **[Guía de contribución (`CONTRIBUTING.md`)](CONTRIBUTING.md)** · **[Cambios (`CHANGELOG.md`)](CHANGELOG.md)** · **[Seguridad (`SECURITY.md`)](SECURITY.md)**

---

## Licencia

Licenciado de forma dual, a tu elección, bajo cualquiera de las siguientes:

- **Apache License, Version 2.0** ([`LICENSE-APACHE`](LICENSE-APACHE))
- **MIT License** ([`LICENSE-MIT`](LICENSE-MIT))

Cualquier contribución enviada para incluirse en el proyecto se licenciará de la misma manera (dual `MIT OR Apache-2.0`), salvo indicación explícita en contrario.
