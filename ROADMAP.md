# Michi DB — Roadmap

Base de datos transaccional distribuida, escrita desde cero, **sin dependencias externas**.

## Norte

Matar nodos al azar, partir la red, corromper discos y desincronizar relojes, sin que ninguna transacción confirmada se pierda, se duplique ni se lea en un estado imposible. En términos técnicos: **linearizabilidad + serializabilidad + durabilidad bajo un modelo de fallas escrito antes del código**.

Prueba de aceptación final:

```
michi chaos --nodes 3 --kill-random --partition --corrupt --hours 24
```

→ cero violaciones, con cada falla reproducible desde su semilla.

## Decisiones cerradas

- **Zero dependency**: ningún crate de terceros, solo `core`/`std`. Las únicas `[dependencies]` son crates hermanos por `path`. Se permiten herramientas externas en CI (SQLite como oráculo diferencial, `netem`, `libfaketime`) pero **nunca enlazadas al binario**. El modelo de referencia propio es el oracle principal, para que el proyecto funcione aunque no exista CI. El binario estático, `#![no_std]`, allocator propio y syscalls crudos quedan para **S26**.
- **Ritmo**: rachas intensivas. No hay fechas: el roadmap es una lista ordenada de *slices cerrados*, cada uno dimensionado para 1–3 semanas de trabajo intenso.
- **Orden**: primero el núcleo difícil e invisible, con un **SQL fino** adelantado en S11 para que cada ciclo cierre con algo visible. El JIT x86-64 queda en S22 porque necesita un IR de expresiones estable; el trabajo de bajo nivel entra ya en S4.
- **Releases**: `v0.1` al cerrar el Ciclo B (10.000 kills, 0 pérdidas). `v1.0` al cerrar el Ciclo D (clúster de 3 nodos con caos real).

## Arquitectura

Workspace de Cargo con **un único binario** (`michi-cli` → `michi`) y el resto crates biblioteca. Dirección de dependencias estrictamente acíclica:

```
michi-core          (sin dependencias)
michi-rng           (sin dependencias)
michi-wal           (sin dependencias)
michi-verify        → michi-core, michi-rng
michi-traits        → michi-core
michi-sim           → michi-core, michi-rng, michi-traits
michi-storage       → michi-rng, michi-wal
michi-txn           → michi-rng, michi-wal, michi-verify
michi-sql           → michi-txn, michi-rng, michi-verify, michi-wal
michi-net           → michi-core, michi-rng, michi-traits, michi-wal
michi-raft          → michi-core, michi-rng, michi-traits, michi-wal, michi-verify
michi-shard         → michi-core, michi-rng, michi-wal
michi-codegen       → michi-rng
michi-nostd         (sin dependencias · #![no_std] · solo core)
michi-embed         → michi-storage   [staticlib C-ABI · include/michi.h]
michi-cli           → michi-sim, michi-verify, michi-wal, michi-storage, michi-txn, michi-sql, michi-net, michi-raft, michi-shard, michi-codegen, michi-nostd, michi-embed   [único binario]
```

Mapa de crates y dónde aterriza cada slice:

| Crate | Responsabilidad | Slices |
|---|---|---|
| `michi-core` | Tipos base, `Delivery`, `Digest`, errores, config | S1 |
| `michi-rng` | PCG32, `fork`, semillas reproducibles | S1 |
| `michi-traits` | `Clock`/`Network`/`Storage`/`Consensus` + impls simuladas y reales | S1, S12 |
| `michi-sim` | Event loop, cola `(at, seq)`, scheduler de caos, replay | S1, S14 |
| `michi-verify` | Modelo de referencia, checker de linealizabilidad, property runner, fuzzer, model checker | S2, S3, S25 |
| `michi-wal` | CRC32C/xxHash64, varint, formato versionado, SIMD bitpacking, syscalls crudos, WAL, group commit, replay | S4, S5 |
| `michi-storage` | MemTable, SSTables, bloom, compaction, índices, motor columnar | S5, S6, S23 |
| `michi-txn` | MVCC, TSO, SSI, 2PC, HLC | S8–S10, S18 |
| `michi-raft` | Consenso, log, snapshots, membership | S13–S15 |
| `michi-net` | Transporte, gossip, cifrado, anti-entropy | S12, S16 |
| `michi-sql` | Parser, binder, optimizador, ejecución | S11, S20, S21 |
| `michi-codegen` | JIT x86-64, instruction selection, register allocation | S22 |
| `michi-nostd` | Modo núcleo, allocator propio, syscalls crudos | S26 |
| `michi-cli` | **Único binario**, comandos `michi` | S1 en adelante |

Actualmente existen 16 crates (roadmap S1–S32 completo). Jamás se añade una dependencia externa.

## Reglas fijas

1. Un solo repo, un solo binario.
2. Traits `Clock`, `Network`, `Storage` desde el día 1, con implementación simulada y real.
3. Cada slice termina con `cargo test` verde **y un comando de una línea que lo demuestra**.
4. «Enorme» = el mismo camino `put → WAL → disco → réplica → consulta → verificación` haciéndose más profundo; nunca capas horizontales a medio hacer.
5. Nunca se cierra una racha a mitad de slice. Si la racha se acaba, se corta en el último hito verde.
6. **Protocolo de pausa**: al cerrar una racha se actualiza `STATUS` con el último slice, el seed del último fallo, el siguiente slice y su entrada. Al volver, se ejecuta el comando de demostración antes de leer una sola línea de código. Si no funciona, se arregla antes de avanzar.
7. **Drive siempre**: al cerrar cada slice se reempaqueta `.git` y se sube a Drive en `/michi-db/michi-db-git.tar.gz`, archivando la copia anterior como `michi-db-git-s<N>.tar.gz`.
8. **RFC-first**: a partir de S13, cada slice/subsistema arranca con un RFC (`rfcs/NNNN-*.md`, estado `Proposed`) que fija diseño, formato, invariantes y criterios de aceptación antes de escribir código; al cerrar el slice pasa a `Implemented`.

## Roadmap por ciclos

### Ciclo A · El oracle antes que el código

- **S1** PRNG propio (PCG32 con `fork` por subsistema), traits `Clock`/`Network`/`Storage` con implementaciones simuladas, cola de eventos determinista ordenada por `(at, seq)`, event loop con semilla y digest de la ejecución. *(cerrado)*
- **S2** Modelo KV de referencia ejecutable + checker de linealizabilidad sobre historias de invocación/respuesta + contraejemplo mínimo. *(cerrado)*
- **S3** Property runner propio, `michi verify --seed N`, golden de historias y mutation test del checker: romper el modelo a propósito y comprobar que el checker falla. *(cerrado)*
- *Cierre visible*: `michi verify --seed 42` imprime el reporte de propiedades con `status: OK`; `michi verify --demo` muestra el contraejemplo mínimo.

### Ciclo B · Un nodo que no miente → `v0.1` *(cerrado)*

- **S4** CRC32C/xxHash propios, varint, formato binario versionado con golden files, syscalls crudos para `fsync`/`mmap`, SIMD en el bitpacking. *(cerrado)*
- **S5** WAL + group commit + skiplist/MemTable + replay tras reinicio. *(cerrado)*
- **S6** SSTables por bloques, bloom filters, índice sparse, flush, merge de niveles y compaction. *(cerrado)*
- **S7** Inyección de fallas por syscall, 10.000 kills y corrupción por checksum. *(cerrado)*
- *Cierre visible*: `michi bench crash --seed 42` → «0 pérdidas, 0 lecturas corruptas».

### Ciclo C · Transacciones y primera superficie visible *(cerrado)*

- **S8** MVCC + TSO + snapshot isolation. *(cerrado)*
- **S9** SSI + wait-for graph + detección de deadlocks + `AS OF` + GC de versiones. *(cerrado)*
- **S10** Historias concurrentes aleatorias contra el modelo: el write skew falla con SI y pasa con SSI. *(cerrado)*
- **S11** SQL fino: lexer/parser de `PUT`/`GET`/`SELECT`/`WHERE`, `EXPLAIN` mínimo y REPL con resaltado. *(cerrado)*
- *Cierre visible*: `michi shell` con consultas reales sobre el nodo durable.

### Ciclo D · Consenso y clúster real → `v1.0` *(cerrado)*

- **S12** Transporte propio (framing, flow control) + implementaciones simulada y real de los traits. *(cerrado)*
- **S13** Raft: elección, log, `term/vote` persistentes, snapshots y read leases. *(cerrado — RFC-0001)*
- **S14** Simulador de caos: particiones, delays, restarts y clock skew; invariantes de Raft chequeadas en runtime; miles de semillas reproducibles. *(cerrado — RFC-0002)*
- **S15** Joint consensus, membership, learners y witnesses. *(cerrado — RFC-0003)*
- **S16** Procesos reales: gossip sin DNS, failure detector phi-accrual, ChaCha20-Poly1305 con claves rotadas, Merkle anti-entropy, hinted handoff y read repair. *(cerrado — RFC-0004)*
- *Cierre visible*: `michi chaos --nodes 3 --seed 42` → cero violaciones, linealizable, cifrado y reproducible.

### Ciclo E · Escala y lenguaje completo *(cerrado)*

- **S17** Sharding rango/hash + split/merge en caliente + rebalanceo online. *(cerrado — RFC-0005)*
- **S18** 2PC + Percolator + HLC + global secondary indexes + quórums flexibles. *(cerrado — RFC-0006)*
- **S19** Geo-particionamiento, follower reads, multi-región y escrow/CRDTs. *(cerrado — RFC-0007)*
- **S20** SQL completo: binder, catálogo, tipos numéricos exactos, CTEs, window functions, UDFs, DDL y migraciones. *(cerrado — RFC-0008)*
- **S21** Optimizador por costos con histogramas y sketches propios, ejecución vectorizada, `EXPLAIN (ANALYZE, TRACE)`, wire protocol propio (+ Postgres), import/export y YCSB/TPC-C propios. *(cerrado — RFC-0009)*
- *Cierre visible*: `michi shell --pgwire-test` y `michi bench sql --seed 42` con TPC-C correcto y `status: OK`.

### Ciclo F · Motores y verificación *(cerrado)*

- **S22** Codegen x86-64 propio (instruction selection + register allocation) verificado contra el intérprete en 100k expresiones. *(cerrado — RFC-0010)*
- **S23** Motor columnar + Elias-Fano/LZ4-like/dictionary + índices invertido/R-tree/HNSW → HTAP. *(cerrado — RFC-0011)*
- **S24** Cifrado en reposo, deduplicación, snapshots incrementales, PITR, scrub continuo y cadenas tamper-evident. *(cerrado — RFC-0012)*
- **S25** Model checker con reducción de orden parcial, spec TLA+-like ejecutable, fuzzer propio, replay de bugs, `doctor`, `ui`, métricas y tracing distribuido. *(cerrado — RFC-0013)*
- **S26** Modo núcleo: `#![no_std]`, allocator propio, syscalls crudos y binario estático sin libc, con **el mismo `put` de S2** verificado por **el mismo checker**. *(cerrado — RFC-0014)*
- *Cierre visible*: `michi nostd --seed 42` y `ldd /tmp/michi-nostd-build/michi-nostd-static` → «not a dynamic executable» (25 KB).

### Ciclo G · Lo inagotable y camino a producción (S27–S32) → `v2.0.0` *(cerrado)*

- **S27** **EPaxos (consenso 1-RTT sin líder)**: instancias por réplica, grafo de dependencias `(deps, seq)`, *fast-path* 1-RTT sin líder, *slow-path* ante conflictos y ejecución por SCC (Tarjan) verificada con `michi-verify`. *(cerrado — RFC-0015)*
- **S28** **Índices aprendidos (RMI)**: Recursive Model Index de 2 niveles con cotas exactas `[min_err, max_err]` sobre SSTables ordenadas, comparado en latencia y comparaciones contra búsqueda binaria e índice *sparse*. *(cerrado — RFC-0016)*
- **S29** **Modo embebido C-ABI + Spec pública de formatos en disco**: biblioteca embebida con `include/michi.h` verificada con cliente real compilado en C (`gcc`) + especificación formal `docs/disk-format-spec.md` (`MCHI`, `MSST`, `MMAN`, `MNET`, `MENC`) con vectores de bytes. *(cerrado — RFC-0017)*
- **S30** **Servidor unificado persistente (`michi serve`)**: daemon TCP multi-cliente sobre Postgres v3 wire protocol conectado de punta a punta a SQL persistente sobre LSM/WAL + MVCC/SSI, transacciones `BEGIN/COMMIT/ROLLBACK` en wire, autenticación y endpoints HTTP `/health` + `/metrics`. *(cerrado — RFC-0018)*
- **S31** **Almacenamiento desagregado y drivers**: separación compute/page-server sobre TCP + driver cliente ligero con *prepared statements* y *pooling*. *(cerrado — RFC-0019)*
- **S32** **Soak & Chaos operativo + CI/CD + `v2.0.0`**: `michi soak` multi-worker con *rolling restarts*, 0 pérdidas, linealizable, matriz CI completa de 33 checks en GitHub Actions + workflow `release.yml` con auto-tag/release y tag **`v2.0.0`**. *(cerrado — RFC-0020)*
- *Cierre visible*: `michi soak --seed 42 --rounds 5 --workers 4` → `lost=0 corrupted=0 rollback_leaks=0 linearizable=true status: OK`.

### Ciclo H · Endurecimiento a producción (S33–S36) → `v2.1.0` *(cerrado)*

- **S33 (`MICHI-033`)** **SQL relacional persistente en `michi serve`**: `CREATE TABLE`/`INSERT`/`UPDATE`/`JOIN`/`GROUP BY` sobre `DurableRelDb` (WAL CRC32C + `fsync` + replay) integrado al daemon Postgres v3. *(cerrado — RFC-0021)*
- **S34 (`MICHI-034`)** **Clúster HA (`michi serve` sobre Raft real)**: 3 nodos TCP cifrados con replicación mayoritaria y failover automático de líder bajo tráfico pgwire. *(cerrado — RFC-0022)*
- **S35 (`MICHI-035`)** **Seguridad real: SCRAM-SHA-256 (RFC 5802) + RBAC**: HMAC-SHA-256, PBKDF2, autenticación mutua SCRAM-SHA-256 y roles `Admin`/`Writer`/`Reader` en `michi serve`. *(cerrado — RFC-0023)*
- **S36 (`MICHI-036`)** **Benchmarks públicos y write-up técnico**: `michi bench report --seed 42`, `docs/benchmarks.md` y CI completo S1–S36 (37 checks E2E). *(cerrado — RFC-0024)*

## Escala

32 slices (S1–S26 cerrados, S27–S32 en Ciclo G), 15+ crates, un binario principal (`michi`) más modo embebido C-ABI y binario estático `#![no_std]` de 25 KB. El proyecto no muere por dificultad sino por amplitud; la regla del slice vertical es la única defensa.
