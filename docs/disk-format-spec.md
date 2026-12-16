# Especificación Formal de Formatos Binarios de Michi DB

Este documento especifica byte-a-byte todos los formatos persistentes y de red versionados de **Michi DB** (`MCHI` v1, `MSST` v1, `MMAN` v1, `MNET` v1 y `MENC` v1).

## Convenciones generales

- **Orden de bytes (*endianness*)**: todos los enteros fijos (`u16`, `u32`, `u64`) usan **little-endian** salvo indicación explícita.
- **Varints**: codificación **LEB128 sin signo** (`u64`), 7 bits de datos por byte, bit `0x80` = continuación.
- **CRC32C**: polinomio Castagnoli `0x82F63B78` (forma reflejada), estado inicial `0xFFFFFFFF`, XOR final `0xFFFFFFFF`. Vector de control: `crc32c("123456789") = 0xe3069283`.
- **SHA-256**: FIPS 180-4 estándar. Vector de control: `sha256("abc") = ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`.
- **AEAD**: ChaCha20-Poly1305 conforme a RFC 8439 (clave 32 bytes, nonce 12 bytes, tag 16 bytes).

---

## 1. `MCHI` v1 — Frames de WAL (`michi-wal::format`)

Cada frame tiene un header fijo de **16 bytes** seguido inmediatamente por `payload_len` bytes de payload.

| Offset | Tamaño | Tipo | Campo | Descripción |
|---:|---:|---|---|---|
| `0` | 4 | `[u8; 4]` | `magic` | Constante ASCII `"MCHI"` (`4d 43 48 49`) |
| `4` | 1 | `u8` | `version` | `1` (`0x01`) |
| `5` | 1 | `u8` | `kind` | `0 = Header`, `1 = Put`, `2 = Delete` |
| `6` | 2 | `u16` | `flags` | Reservado (`0` en v1) |
| `8` | 4 | `u32` | `payload_len` | Longitud en bytes del payload |
| `12` | 4 | `u32` | `header_crc32c` | `crc32c(frame[0..12])` |
| `16` | `payload_len` | `[u8]` | `payload` | Para `Put`: `varint(klen) \|\| varint(vlen) \|\| key \|\| val` |

**Vectores golden verificados (`crates/michi-wal/golden/format-v1.txt`)**:
- `frame(empty)`: `4d43484901000000000000009e55a555`
- `frame(put("michi", "wal-v1"))`: `4d434849010100000d000000fb81856d05066d6963686977616c2d7631`
- `frame(delete("k3"))`: `4d43484901020000020000008f2fc43a6b33`

---

## 2. `MSST` v1 — SSTables por Bloques (`michi-storage::sstable`)

Disposición secuencial del archivo SSTable:

```text
[ Data Block 0 ] [ Data Block 1 ] ... [ Data Block K-1 ] [ Sparse Index ] [ Bloom Filter + CRC32C ] [ Footer (52 bytes) ]
```

- **Data Block**: secuencia de entradas ordenadas por clave (`varint(lsn) || tag || varint(klen) || [varint(vlen)] || key || [val]`, con `tag = 1` para Value y `tag = 2` para Tombstone), finalizada por `crc32c(block_body)` de 4 bytes.
- **Sparse Index**: lista de entradas `(first_key, last_key, offset: u64, size: u32)` con `crc32c` al final.
- **Bloom Filter**: filtro Bloom basado en `xxhash64` (`seed = 0`) + `crc32c` de 4 bytes.
- **Footer (52 bytes fijos al final del archivo)**:

| Offset | Tamaño | Tipo | Campo | Descripción |
|---:|---:|---|---|---|
| `0` | 4 | `[u8; 4]` | `magic` | `"MSST"` (`4d 53 53 54`) |
| `4` | 1 | `u8` | `version` | `1` |
| `5` | 1 | `u8` | `level` | Nivel LSM (`0..N`) |
| `6` | 2 | `u16` | `reserved` | `0` |
| `8` | 8 | `u64` | `index_offset` | Offset de inicio del índice *sparse* |
| `16` | 4 | `u32` | `index_len` | Longitud en bytes del índice *sparse* |
| `20` | 8 | `u64` | `bloom_offset` | Offset de inicio del filtro Bloom |
| `28` | 4 | `u32` | `bloom_len` | Longitud en bytes del filtro Bloom + CRC |
| `32` | 8 | `u64` | `entry_count` | Cantidad total de entradas en la tabla |
| `40` | 8 | `u64` | `max_lsn` | Mayor LSN contenido |
| `48` | 4 | `u32` | `footer_crc32c` | `crc32c(footer[0..48])` |

---

## 3. `MMAN` v1 — Manifest Atómico LSM (`michi-storage::lsm`)

Escrito siempre a `MANIFEST.tmp` con `fsync` y promovido atómicamente vía `rename()` a `MANIFEST`:

| Offset | Tamaño | Tipo | Campo | Descripción |
|---:|---:|---|---|---|
| `0` | 4 | `[u8; 4]` | `magic` | `"MMAN"` (`4d 4d 41 4e`) |
| `4` | 1 | `u8` | `version` | `1` |
| `5` | 8 | `u64` | `next_sst_id` | Siguiente identificador monotónico de SSTable |
| `13` | 8 | `u64` | `max_lsn` | Mayor LSN persistido |
| `21` | 4 | `u32` | `table_count` | Número `T` de SSTables activas |
| `25` | `9 * T` | `(u64, u8)[]` | `tables` | Pares `(sst_id: u64, level: u8)` |
| `25 + 9*T` | 4 | `u32` | `manifest_crc32c` | `crc32c(manifest[0..25+9*T])` |

---

## 4. `MNET` v1 — Wire Protocol de Red (`michi-net::frame`)

Frame binario de transporte con **doble checksum CRC32C** (header independiente + payload):

| Offset | Tamaño | Tipo | Campo | Descripción |
|---:|---:|---|---|---|
| `0` | 4 | `[u8; 4]` | `magic` | `"MNET"` (`4d 4e 45 54`) |
| `4` | 1 | `u8` | `version` | `1` |
| `5` | 1 | `u8` | `kind` | `1=Ping, 2=Pong, 3=Data, 4=Ack, 5=Credit, 6=Raft, 7=Gossip` |
| `6` | 2 | `u16` | `flags` | Bit `0x0001`: payload cifrado AEAD |
| `8` | 8 | `u64` | `seq` | Secuencia de mensaje |
| `16` | 8 | `u64` | `from` | `NodeId` emisor |
| `24` | 8 | `u64` | `to` | `NodeId` receptor |
| `32` | 4 | `u32` | `payload_len` | Máximo 16 MiB (`16_777_216`) |
| `36` | 4 | `u32` | `header_crc32c` | `crc32c(frame[0..36])` |
| `40` | `payload_len` | `[u8]` | `payload` | Carga útil (en claro o AEAD) |
| `40 + len` | 4 | `u32` | `payload_crc32c` | `crc32c(payload)` |

---

## 5. `MENC` v1 — Bloques Cifrados en Reposo (`michi-storage::crypto_rest`)

Formato de cada bloque/chunk cifrado en reposo bajo `RestKeyRing` (jerarquía KEK/DEK):

| Offset | Tamaño | Tipo | Campo | Descripción |
|---:|---:|---|---|---|
| `0` | 4 | `[u8; 4]` | `magic` | `"MENC"` (`4d 45 4e 43`) |
| `4` | 4 | `u32` | `key_id` | Época de DEK activa que cifró el bloque |
| `8` | 12 | `[u8; 12]` | `nonce` | Nonce de 96 bits para ChaCha20-Poly1305 |
| `20` | `N` | `[u8; N]` | `ciphertext` | Texto cifrado con `AAD = "MENC" \|\| key_id_le \|\| external_aad` |
| `20 + N` | 16 | `[u8; 16]` | `poly1305_tag` | Etiqueta de autenticación verificada en tiempo constante |
