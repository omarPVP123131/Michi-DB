# Almacenamiento, WAL, SSTables y Syscalls Crudos

Cubre los crates **`michi-wal`** y **`michi-storage`** (Ciclo B / `v0.1.0`).

## 1. Primitivas de bajo nivel (`michi-wal`)

- **CRC32C (`checksum.rs`)**: polinomio Castagnoli (`0x82f63b78`) con tabla de 256 entradas generada en tiempo de compilación (`const fn`), verificada contra implementación bit-a-bit y el vector estándar `crc32c("123456789") == 0xe3069283`.
- **xxHash64 (`checksum.rs`)**: implementación completa de 64 bits validada contra los vectores oficiales `""`, `"a"` y `"abc"`.
- **Varint LEB128 (`varint.rs`)**: codificación/decodificación `u64` con detección explícita de `Truncated` y `Overflow` (>10 bytes o bit 64 inválido).
- **Bitpacking con SSE2 (`bitpack.rs`)**: empaquetado general de 1..32 bits por valor más ruta vectorizada **SSE2** (`_mm_packs_epi32`, `_mm_packus_epi16`, `_mm_unpacklo_epi8`/`_mm_unpackhi_epi8`) para el caso alineado a 8 bits con detección en runtime (`is_x86_feature_detected!("sse2")`).
- **Syscalls crudos x86-64 (`sys.rs`)**: `RawFile` y `Mmap` invocan directamente la instrucción `syscall` vía `core::arch::asm!` para `openat` (257), `read` (0), `write` (1), `close` (3), `lseek` (8), `mmap` (9), `munmap` (11), `fsync` (74) y `ftruncate` (77), con un inyector de fallas *thread-local* para pruebas de crash sin overhead en uso normal.

## 2. Formato de frames y WAL (`format.rs`, `wal.rs`)

### Frame binario versionado (`MCHI` v1)

```text
[ magic: 4B "MCHI" ][ version: 1B = 1 ][ kind: 1B ][ flags: 2B LE ]
[ payload_len: 4B LE ][ header_crc32c: 4B LE ][ payload: N bytes ]
```

Los registros del WAL (`flags = 0x0001`) encapsulan dentro de `payload`:

```text
[ lsn: varint ][ key_len: varint ][ (val_len: varint) ][ key ][ (val) ][ payload_crc32c: 4B LE ]
```

Esto protege tanto el encabezado como cada byte del cuerpo contra corrupción y escrituras partidas (*torn writes*).

### Group Commit y recuperación

- `Wal::commit_group` y **`GroupCommitWal`** (protocolo líder-seguidor sobre `Mutex` + `Condvar`) fusionan múltiples `WriteBatch` concurrentes en un **único `write_all` + un único `fsync`**.
- Al abrir un WAL existente:
  - `ReplayMode::Strict`: falla ante cualquier corrupción o cola incompleta (`WalError::Corrupted { offset }`).
  - `ReplayMode::TruncateTail`: reproduce todos los registros válidos y recorta la cola partida con `ftruncate` + `fsync`, preservando la monotonicidad de `next_lsn`.

## 3. Árbol LSM multinivel (`michi-storage`)

### SkipList en arena y MemTable (`skiplist.rs`, `memtable.rs`)

- SkipList segura (sin punteros crudos) respaldada por un `Vec<Node>` indexado por `usize` y generador de niveles determinista (`Pcg32`, factor `p = 1/4`, hasta 16 niveles).
- Ordenada por **`(key ASC, lsn DESC)`**: las búsquedas por clave encuentran la versión más reciente en `O(log N)` y soportan lecturas por snapshot (`get_at(key, snapshot_lsn)`).

### SSTables por bloques (`sstable.rs`, `bloom.rs`)

```text
+-------------------------------------------------------+
| Data Block 0: entradas (key ASC, lsn DESC) + CRC32C   |
| Data Block 1: ...                          + CRC32C   |
| ...                                                   |
| Sparse Index: (first_key, last_key, off, sz) + CRC32C |
| Bloom Filter: xxhash64 doble hashing       + CRC32C   |
| Fixed Footer (52 bytes): "MSST" v1 + offsets + CRC32C |
+-------------------------------------------------------+
```

- Las divisiones de bloques ocurren solo en cambios de clave, garantizando rangos disjuntos y búsqueda binaria exacta en el índice *sparse* (`partition_point`).
- Cada consulta verifica `[min_key, max_key]` → filtro Bloom → bloque único con validación de CRC32C.

### Flush, MANIFEST atómico y Compaction (`lsm.rs`)

1. Al superar `memtable_flush_bytes`, `Lsm::flush()` escribe un nuevo SSTable en `L0` (`write_all` + `fsync`).
2. Persiste `MANIFEST` de forma atómica (`MANIFEST.tmp` + `fsync` + `rename`, protegido con magic `"MMAN"` y CRC32C).
3. Recién entonces resetea `wal.log` preservando `next_lsn > max_sst_lsn`.
4. **Compaction por niveles**: cuando `L0` alcanza el umbral, realiza un **K-way merge** de todo `L0` más los SSTables solapados de `L1`, deduplica claves quedándose con el LSN más alto, y **purga tombstones** automáticamente al compactar sobre el nivel más profundo. Los archivos viejos solo se borran después de persistir el nuevo `MANIFEST`.
