# RFC-0012: Cifrado en Reposo, Deduplicación, Snapshots Incrementales, PITR, Scrub Continuo y Cadenas Tamper-Evident (`michi-storage`) — S24

- **Estado**: Implemented
- **Slice**: S24 (Ciclo F · Motores y verificación)
- **Crate(s)**: `michi-storage`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Completar la capa de durabilidad y seguridad en reposo de `michi-storage` (cero dependencias externas) con seis capacidades integradas sobre el camino real de datos: **cifrado autenticado en reposo** con rotación de claves de datos (DEK/KEK), **almacén de bloques deduplicados por contenido** (*content-addressed chunk store* con SHA-256 propio), **snapshots incrementales** con manifiestos verificados, **Point-In-Time Recovery (PITR)** sobre snapshots + archivo de WAL hasta un LSN objetivo exacto, **scrubbing continuo** que detecta *bit-rot* silencioso en disco y **cadenas tamper-evident** (hash-chain criptográfica de registros/auditoría que detecta cualquier alteración, borrado o reordenamiento).

## 2. Diseño detallado

- **Primitivas propias (`crypto_rest.rs`)**:
  - `sha256(data)` conforme a FIPS 180-4 (verificado con vectores oficiales NIST).
  - Envoltorio AEAD en reposo (ChaCha20-Poly1305 RFC 8439) con `KeyRing` multi-época (`key_id`, rotación en caliente y re-cifrado de bloques).
- **Deduplicación y Snapshots Incrementales (`backup.rs`)**:
  - `ChunkStore`: divide blobs/SSTables en chunks direccionados por `sha256(plaintext)`, cifra cada chunk antes de escribirlo en disco y evita duplicar chunks ya presentes (`dedup_ratio`).
  - `IncrementalSnapshot`: referencia un snapshot base + sólo los chunks nuevos/modificados, permitiendo restaurar el estado completo con verificación criptográfica de cada chunk.
  - `PitrManager`: combina el snapshot base anterior al LSN objetivo + replay selectivo del archivo de WAL hasta `target_lsn`, restaurando el estado exacto en cualquier punto pasado.
- **Scrub continuo y Cadenas Tamper-Evident (`audit.rs`)**:
  - `Scrubber`: recorre chunks y archivos en disco verificando etiquetas AEAD + digest SHA-256, reportando bloques sanos vs corruptos tras inyección deliberada de *bit-rot*.
  - `TamperEvidentChain`: registro append-only donde `entry_hash = sha256(prev_hash || seq || lsn || payload_hash)` con `verify()` estricto que rechaza alteración de contenido, truncado intermedio o reordenamiento.

## 3. Criterios de aceptación verificables

- Tests unitarios: vectores oficiales SHA-256, cifrado en reposo + rotación de claves + rechazo de ciphertext alterado, deduplicación > 2x en snapshots incrementales consecutivos, PITR exacto a múltiples LSNs históricos, detección 100% de bit-rot en `Scrubber` y detección de tampering en `TamperEvidentChain`.
- **Comando de demostración**: `michi security --seed 42` con métricas de cifrado/rotación, deduplicación, PITR exacto, bit-rot detectado, tamper chain y `status: OK`.

## 4. Fuera de alcance

- Model checker con reducción de orden parcial (POR), spec TLA+-like, fuzzer propio, `doctor`, `ui`, métricas y tracing (→ **S25**).
