# Arquitectura de Michi DB

## 1. Principios de diseño

**Michi DB** se construye bajo cinco restricciones que moldean todo el código:

1. **Zero external dependencies**: cada crate compila únicamente contra `core` y `std` (más crates hermanos por `path`). Esto convierte cada primitiva —CRC32C, xxHash64, PCG32, varint, ChaCha20-Poly1305, SkipList, parser SQL, oráculos de verificación— en un subsistema comprensible, auditable y bajo control total.
2. **Un solo binario, workspace modular**: todos los módulos son bibliotecas (`lib`) con fronteras claras y un único punto de entrada ejecutable (`michi-cli` → `michi`).
3. **Todo el I/O detrás de traits**: `Clock`, `Network`, `Storage` y `Consensus` viven en `michi-traits`. El mismo motor lógico corre sobre implementaciones simuladas deterministas (en un solo hilo con semilla `Pcg32`) y sobre implementaciones reales (`TcpListener`/`TcpStream`, disco + `fsync`, reloj monotónico).
4. **Oráculos antes que optimizaciones**: antes de escribir el motor de disco o el consenso se construyeron el oráculo de linealizabilidad (`michi-verify`) y el verificador de las 5 invariantes de Raft (`michi-raft::invariants`).
5. **Slices verticales y RFC-first**: cada slice extiende el camino completo `cliente → SQL → transacción → consenso → red → WAL/LSM → verificación` con un comando demostrable y un RFC aprobado.

## 2. Flujo de datos de punta a punta

```text
  michi shell / cliente
          │
          ▼
   ┌─────────────┐   lexer (spans) → parser → planificador (IndexPointLookup / RangeScan / FullScan)
   │  michi-sql  │
   └──────┬──────┘
          ▼
   ┌─────────────┐   TSO lock-free · MVCC · SI / SSI (rw-anticonflicts) · LockManager (WFG) · AS OF · GC
   │  michi-txn  │
   └──────┬──────┘
          ▼
   ┌─────────────┐   Raft (§5-§8) · WalRaftStore · Snapshots · ReadIndex/Leases · Joint Consensus · Learners/Witnesses
   │ michi-raft  │
   └──────┬──────┘
          ▼
   ┌─────────────┐   MNET v1 (doble CRC32C) · FlowController · ChaCha20-Poly1305 (KeyRing) · SWIM Gossip · Phi-Accrual · Merkle
   │  michi-net  │
   └──────┬──────┘
          ▼
   ┌─────────────┐   SkipList en arena · MemTable · Bloom (xxHash64) · SSTables por bloques · Leveled Compaction · MANIFEST
   │michi-storage│
   └──────┬──────┘
          ▼
   ┌─────────────┐   MCHI v1 WAL · Group Commit líder-seguidor · SSE2 bitpacking · syscalls crudos x86-64 (asm!)
   │  michi-wal  │
   └─────────────┘
```

## 3. Grafo de dependencias de crates

El grafo es **estrictamente acíclico** (verificado en CI mediante `cargo tree`):

```text
michi-core          (sin dependencias)
michi-rng           (sin dependencias)
michi-wal           (sin dependencias)
michi-traits        → michi-core
michi-verify        → michi-core, michi-rng
michi-sim           → michi-core, michi-rng, michi-traits
michi-storage       → michi-rng, michi-wal
michi-txn           → michi-rng, michi-wal, michi-verify
michi-sql           → michi-txn
michi-net           → michi-core, michi-rng, michi-traits, michi-wal
michi-raft          → michi-core, michi-rng, michi-traits, michi-wal, michi-verify
michi-cli           → todos los crates anteriores (único binario: michi)
```

## 4. Estructura del repositorio

```text
Michi-DB/
├── Cargo.toml                  # Workspace virtual (resolver = "2")
├── README.md                   # Entrada principal
├── ROADMAP.md                  # Plan por ciclos (S1–S26) y reglas fijas
├── STATUS.md                   # Checkpoint vivo del protocolo de pausa
├── CHANGELOG.md                # Historia por versiones (v0.1.0, v1.0.0)
├── CONTRIBUTING.md             # Reglas de contribución y verificación
├── SECURITY.md                 # Modelo de amenazas y alcance criptográfico
├── LICENSE-MIT / LICENSE-APACHE
├── .github/workflows/ci.yml    # CI en GitHub Actions
├── docs/                       # Documentación técnica por subsistema
├── rfcs/                       # RFC-0000 (plantilla) y RFCs numerados
└── crates/                     # 12 crates biblioteca + binario único
```
