# RFC-0017: Modo Embebido C-ABI (`include/michi.h`) y Especificación Formal de Formatos en Disco (`michi-embed`) — S29

- **Estado**: Implemented
- **Slice**: S29 (Ciclo G · Lo inagotable y camino a producción)
- **Crate(s)**: `michi-embed` (nuevo), `michi-cli`, `docs/disk-format-spec.md`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Publicar dos pilares de interoperabilidad real para que aplicaciones externas puedan usar **Michi DB** sin pasar por Rust ni depender de su código fuente interno:

1. **Biblioteca embebida C-ABI (`crates/michi-embed`, `crate-type = ["rlib", "staticlib"]`)** + header oficial **`include/michi.h`** con API estable `extern "C"` (`michi_open`, `michi_close`, `michi_put`, `michi_get`, `michi_delete`, `michi_flush`, `michi_free`) respaldada directamente por nuestro motor durable `Lsm` (WAL + SSTables + MANIFEST), verificada compilando y ejecutando un **programa cliente real en C con `gcc`**.
2. **Especificación formal pública de los formatos binarios en disco y en red (`docs/disk-format-spec.md`)** cubriendo byte-a-byte los cinco formatos versionados de Michi DB (**`MCHI` v1**, **`MSST` v1**, **`MMAN` v1**, **`MNET` v1** y **`MENC` v1**), con *magic*, endianness, offsets exactos, polinomios CRC32C/SHA-256 y vectores de bytes reproducibles.

## 2. Diseño detallado

- **API C-ABI (`crates/michi-embed/src/lib.rs` + `include/michi.h`)**:
  - Handle opaco `typedef struct MichiDb MichiDb;` (sin fugas de tipos internos de Rust).
  - Códigos de retorno explícitos (`MICHI_OK = 0`, `MICHI_NOT_FOUND = 1`, `MICHI_ERR_NULL = -1`, `MICHI_ERR_IO = -2`).
  - `michi_open(const char* dir)` → abre/recupera un `Lsm` durable en `dir`.
  - `michi_put(MichiDb* db, const uint8_t* k, size_t klen, const uint8_t* v, size_t vlen)` → escritura durable vía WAL + MemTable/SSTable.
  - `michi_get(MichiDb* db, const uint8_t* k, size_t klen, uint8_t** out_v, size_t* out_vlen)` → lectura exacta devolviendo buffer liberado con `michi_free(ptr, len)`.
  - `michi_delete`, `michi_flush`, `michi_close` (libera handle y garantiza durabilidad tras reapertura).
- **Verificación C real (`michi embed --seed 42`)**:
  - Compila `libmichi_embed.a`, compila un cliente C real (`examples/c_client.c`) con `gcc` enlazado contra `libmichi_embed.a` + `include/michi.h`, lo ejecuta realizando escrituras, lecturas, borrados, `flush`, cierre y reapertura verificando persistencia real en disco.
- **Especificación pública (`docs/disk-format-spec.md`)**:
  - Documentación completa de `MCHI` (WAL frames), `MSST` (SSTables con Bloom + índice sparse + footer), `MMAN` (manifest atómico), `MNET` (wire protocol con doble CRC32C) y `MENC` (bloques cifrados en reposo ChaCha20-Poly1305 con `key_id` + nonce + tag).

## 3. Criterios de aceptación verificables

- Tests unitarios en `michi-embed` (ciclo completo `open -> put -> get -> delete -> close -> reopen` por FFI).
- Cliente C real compilado con `gcc` contra `include/michi.h` y `libmichi_embed.a` pasando al 100%.
- **Comando de demostración**: `michi embed --seed 42` con `c_client_compiled=true c_client_passed=true spec_formats=5 status: OK`.

## 4. Fuera de alcance

- Daemon TCP unificado persistente `michi serve` (→ **S30**).
