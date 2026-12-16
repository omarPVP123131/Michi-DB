# Benchmarks Reproducibles y Análisis Técnico — Michi DB

Todos los números de este documento se reproducen directamente desde el binario único `michi` (sin crates externos) mediante:

```bash
cargo build --release -p michi-cli --bin michi
./target/release/michi bench report --seed 42
```

## Resultados medidos (`seed=42`, Linux x86-64, `--release`)

| Subsistema | Carga de trabajo | Métrica verificada | Comando dedicado |
|---|---|---|---|
| **LSM Durable OLTP** | 2.000 ops (WAL + MemTable + SSTables + Bloom) | **~116.600 ops/s** (17,2 ms · 3.284 *bloom skips*) | `michi lsm --seed 42 --ops 2000` |
| **Compilador JIT x86-64 (W^X)** | 100.000 expresiones aritméticas + *spilling* | **11,3x – 15,4x speedup** (6,1 ms → 0,54 ms · 0 discrepancias) | `michi jit --seed 42 --exprs 100000` |
| **HTAP Columnar + HNSW** | 1.020 filas sincronizadas + 300 vectores 16-D | Elias-Fano **2,80x** · Dict+RLE **99,26x** · LZ **19,70x** · HNSW recall@5 **1.000** | `michi htap --seed 42` |
| **Índice Aprendido (RMI)** | 50.000 claves × 3 distribuciones (9.000 consultas) | **4,34x menos comparaciones** (15,01 → 3,46 · 0 errores · 20,5 KB) | `michi rmi --seed 42` |
| **CDC SHA-256 + Cifrado en Reposo** | 3 snapshots incrementales + rotación KEK/DEK + PITR | Deduplicación **2,61x** · PITR **5/5** · bit-rot **3/3** | `michi security --seed 42` |
| **Model Checker POR (TLA+-like)** | Clúster 3 nodos (`RaftElectionSpec`) | **96,2% de reducción de estados** (7.614 → 288 estados) | `michi doctor --seed 42` |
| **Consenso EPaxos 1-RTT** | 5 réplicas con claves disjuntas y conflictos concurrentes | 38 commits 1-RTT · 16 2-RTT · 38 ciclos SCC · linealizable | `michi epaxos --seed 42` |
| **HA Raft Cifrado + PgWire** | 3 nodos TCP ChaCha20-Poly1305 + kill de líder en vuelo | Failover automático · **0 pérdidas** · linealizable | `michi ha --seed 42` |
| **Soak `michi serve` + Rolling Restarts** | 5 reinicios × 4 workers concurrentes (`ConnectionPool`) | **0 pérdidas · 0 corruptos · 0 fugas rollback** · linealizable | `michi soak --seed 42 --rounds 5 --workers 4` |
| **Binario Estático `#![no_std]`** | `core` únicamente, allocator `mmap`, syscalls crudos | **25 KB ELF** · `ldd` → `not a dynamic executable` · linealizable | `michi nostd --seed 42` |

## Metodología y honestidad de medición

- **Determinismo**: todas las cargas aceptan `--seed <u64>` sobre `Pcg32` propio para reproducir exactamente los mismos flujos de datos, fallas y semillas de verificación.
- **Verificación acoplada al benchmark**: ningún benchmark reporta `status: OK` sin validar la correctitud de la salida (0 discrepancias JIT vs intérprete, 0 errores RMI vs `binary_search`, 0 pérdidas y linealizabilidad contra `michi_verify::check_kv` en `ha` y `soak`).
- **Alcance**: las mediciones corresponden a ejecución local (*loopback* / disco local Linux x86-64); benchmarks multi-host sobre red WAN quedan como ejercicio externo desplegando los binarios de Release.
