# Verificación Formal, Oráculos y Caos Determinista

La tesis central de **Michi DB** es que no basta con «creer» que un motor distribuido funciona: cada propiedad debe tener un **oráculo falsificable** y un generador determinista reproducible desde un único entero `--seed N`.

## 1. Oráculo de linealizabilidad (`michi-verify/src/lib.rs`)

- Implementa búsqueda con *backtracking* (Wing & Gong / Porcupine) y caché de estados visitados `(linearized_bitset, model.fingerprint())` sobre historias de eventos `Invoke` / `Return` (con soporte de operaciones pendientes).
- Ante una violación, minimiza automáticamente el contraejemplo por *delta-debugging* hasta obtener la subsecuencia mínima no linealizable.
- **Mutation testing (`properties.rs`)**: el property runner verifica que 4 modelos rotos deliberadamente (`blind_get`, `no_write`, `always_present`, `flip_value`) son atrapados siempre — probando que el propio oráculo no tiene falsos negativos.
- **Golden files**: `crates/michi-verify/golden/seed-42.{history,report}` y `crates/michi-wal/golden/format-v1.txt` detectan cualquier cambio accidental en el generador o en el formato binario.

## 2. Oráculo exacto de serializabilidad (`michi-verify/src/serializability.rs`)

- Verifica si una historia de transacciones multi-clave confirmadas admite alguna permutación serial válida (y opcionalmente *strict serializability* respetando el orden en tiempo real).
- Minimiza contraejemplos manteniendo cierre bajo dependencias *write-read* (`all_reads_have_source`), garantizando que todo contraejemplo mínimo sea una anomalía de concurrencia genuina (≥2 transacciones).

## 3. Inyección de fallas por syscall (`michi-wal/src/sys.rs`, `michi-storage/src/crash.rs`)

- Intercepta los syscalls crudos `Open`, `Write` (`Eio` y `PartialWrite` real en disco), `Fsync`, `Truncate`, `Read` y `Mmap` de forma *thread-local*.
- `michi bench crash --seed 42` ejecuta **10.000 kills** sobre un árbol LSM vivo (cruzando writes, flushes y compactions) + **200 pruebas de bit-flip** sobre WAL, SSTables (bloques, índice, Bloom, footer) y `MANIFEST`, exigiendo **`0 pérdidas, 0 lecturas corruptas`**.

## 4. Simulador determinista de caos Raft (`michi-raft/src/chaos.rs`)

- Corre cientos o miles de semillas en un solo hilo con `Pcg32`:
  - Pérdida (8%), duplicación (5%), retraso/reordenamiento (1–4 ticks), particiones simétricas y asimétricas, crashes con reinicio desde `MemoryRaftStore`, *clock skew* por nodo y compactación en caliente.
  - Verifica las **5 invariantes de Raft** (`Election Safety`, `Leader Append-Only`, `Log Matching`, `Leader Completeness`, `State Machine Safety`) en **cada tick** más **linealizabilidad** con `michi-verify` al cierre de cada semilla.
- Si alguna semilla falla, el reporte imprime `failing_seed=<N>` para reproducirla de inmediato con `--seed <N> --seeds 1`.

## 5. Clúster real TCP bajo caos (`michi-cli/src/chaos.rs`)

- `michi chaos --nodes 3 --seed 42` prueba todo el stack real unido: sockets TCP reales, cifrado ChaCha20-Poly1305 con 2 rotaciones de clave en vivo, `WalRaftStore` en disco, Gossip SWIM, Phi-Accrual, kill + restart, partición del líder, Merkle anti-entropy, hinted handoff, read repair y verificación linealizable.
