# Consenso Raft, Red `MNET`, Cifrado y Anti-Entropy

Cubre los crates **`michi-net`** y **`michi-raft`** (Ciclo D / `v1.0.0`).

## 1. Motor de consenso Raft (`michi-raft`)

`RaftNode<S: RaftStore>` es una máquina de estados pura orientada a eventos que implementa `michi_traits::Consensus`:

- **Estado persistente (`WalRaftStore` / `MemoryRaftStore`)**: `current_term`, `voted_for`, `log` y `snapshot` (incluida su `ClusterConfig`) se persisten con CRC32C + `fsync` antes de responder cualquier RPC.
- **Elección y replicación**: timeouts aleatorizados por `Pcg32`, retroceso rápido por `conflict_index`, regla §5.4.2 de commit en término actual, y `match_index = prev_log_index + entries.len()` (evitando la falsa confirmación de entradas obsoletas no verificadas).
- **Lecturas linealizables (Raft §8)**:
  - Al ganar elección, el líder añade y compromete una entrada **no-op** (`leader_start_index`) antes de servir lecturas linealizables.
  - **`ReadLease`**: cada ronda de heartbeats lleva un número `round` cuyo tiempo de envío `sent_tick` ancla el lease (`quorum_sent_tick + (election_min - lease_margin)`), inmune a ACKs retrasados o duplicados y a *clock skew* acotado.
  - **`ReadIndex`**: exige confirmaciones de mayoría de una ronda `>= min_round` iniciada después de la consulta.
- **Snapshots (`compact_log` + `InstallSnapshot`)**: compacta el log hasta `commit_index` y envía el snapshot completo a followers o learners rezagados.
- **Joint Consensus, Learners y Witnesses (`config.rs`, `membership.rs`)**:
  - Cambios de topología en 2 fases (`C_old → C_old,new → C_new`) exigiendo doble mayoría en elecciones, commits, `ReadIndex` y leases.
  - **Self-removal**: si el líder se remueve en `C_new`, cede el liderazgo automáticamente al comprometer `C_new`.
  - **Learners**: reciben log/snapshots sin votar ni bloquear quórum hasta ser promovidos.
  - **Witnesses**: participan en votos y quórum de commit sin materializar comandos en `applied_entries()`.

## 2. Protocolo de transporte `MNET` v1 (`michi-net`)

```text
[ magic: 4B "MNET" ][ version: 1B = 1 ][ kind: 1B ][ flags: 2B LE ]
[ seq: 8B LE ][ from: 8B LE ][ to: 8B LE ][ payload_len: 4B LE ]
[ header_crc32c: 4B LE ][ payload: N bytes ][ payload_crc32c: 4B LE ]
```

- **`FrameDecoder`**: decodificador incremental resistente a fragmentación TCP de hasta 1 byte por lectura y tramas coalescidas.
- **`FlowController`**: control de flujo por ventana de mensajes/bytes y créditos otorgados por `Ack`.
- **`TcpNetwork`**: implementación real de `michi_traits::Network` sobre `TcpListener`/`TcpStream` con hilos de recepción y cierre limpio en `Drop`.

## 3. Cifrado autenticado ChaCha20-Poly1305 (RFC 8439)

- Implementación pura en Rust (`crypto.rs`) sin librerías externas, validada con los vectores oficiales del **RFC 8439** (§2.5.2 Poly1305 y §2.8.2 AEAD).
- **`KeyRing`**: rotación de claves sin tiempo muerto manteniendo la clave activa y la clave previa en ventana de gracia; autentica los metadatos de enrutamiento `(from, to, seq, kind)` como **AAD**.

## 4. Descubrimiento, detección de fallas y reparación

- **Gossip SWIM (`gossip.rs`)**: descubrimiento de nodos sin DNS a partir de una dirección semilla; estados `Alive`/`Suspect`/`Dead` con `incarnation` monotónica y refutación propia.
- **Phi-Accrual Failure Detector (`phi.rs`)**: ventana deslizante de intervalos entre heartbeats y cálculo continuo de `φ(t)` usando aproximación racional propia de `erfc`.
- **Anti-Entropy (`antientropy.rs`)**:
  - **`MerkleTree`**: árbol binario sobre cubetas `xxhash64`; desciende solo por subárboles divergentes (`O(log B)`).
  - **`HintedHandoff`**: encola escrituras para nodos temporalmente inaccesibles y las reproduce al volver (LWW por versión).
  - **`ReadRepair`**: compara réplicas por versión y genera escrituras de reparación hacia las rezagadas.
