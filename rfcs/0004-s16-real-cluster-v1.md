# RFC-0004: Clúster Real, Gossip, Phi-Accrual, ChaCha20-Poly1305 y Anti-Entropy (`v1.0`) — S16

- **Estado**: Implemented
- **Slice**: S16 (Cierre de **Ciclo D → `v1.0`**)
- **Crate(s)**: `michi-net`, `michi-cli` (reusando `michi-core`, `michi-rng`, `michi-traits`, `michi-wal`, `michi-raft`, `michi-verify`)
- **Autor**: Omar Palomares
- **Fecha**: 2026-12-15

## 1. Resumen

Cerrar el **Ciclo D (`v1.0`)** conectando el motor de consenso Raft (`michi-raft`) sobre el transporte TCP real (`michi-net`), con descubrimiento y membership por **Gossip sin DNS**, detector de fallas **Phi-Accrual** (Hayashibara et al.), transporte autenticado y cifrado con **ChaCha20-Poly1305 propio (RFC 8439)** con rotación de claves del clúster, **anti-entropy por Merkle trees**, **hinted handoff** y **read repair**, culminando en el comando `michi chaos` sobre un clúster real de nodos TCP con kills, particiones y verificación de linealizabilidad.

## 2. Motivación y relación con el Norte

S13–S15 verificaron Raft bajo simulación determinista (1.000 semillas, 0 violaciones). S16 cruza la frontera hacia **red y procesos/hilos reales sobre TCP** sin ningún servicio externo (sin DNS, sin etcd, sin CA externa, sin OpenSSL) y entrega el primer hito público **`v1.0`**: un clúster real de 3+ nodos cifrado, auto-descubierto y auto-reparable que resiste kills y particiones con cero pérdidas.

## 3. Arquitectura y grafo de dependencias

Sin crates de terceros; grafo estrictamente acíclico:

```
michi-net  →  michi-core, michi-rng, michi-traits, michi-wal
michi-cli  →  ... + michi-net, michi-raft, michi-verify
```

Nuevos módulos en `crates/michi-net`:
- `src/crypto.rs` — **ChaCha20** + **Poly1305** AEAD (RFC 8439 puro en Rust, vectores oficiales de prueba) + `KeyRing` con rotación por `key_id` sin CA externa.
- `src/gossip.rs` — protocolo **Gossip** estilo SWIM (`Alive` / `Suspect` / `Dead` con `incarnation` monotónica) para descubrimiento de peers sin DNS.
- `src/phi.rs` — **Phi-Accrual Failure Detector** con ventana deslizante de intervalos de heartbeat y cálculo de `φ(t)` sin dependencias matemáticas externas.
- `src/antientropy.rs` — **Merkle Tree** binario sobre rangos de claves (`xxhash64`), sincronización incremental de diferencias, **hinted handoff** para nodos caídos y **read repair** ante lecturas divergentes.
- `src/cluster.rs` — clúster real de nodos sobre `TcpNetwork` cifrado con `KeyRing`, ejecutando `RaftNode<WalRaftStore>` en disco real + nemesis (`kill` / `restart` / `partition` / `heal` / `key_rotate` / `corrupt`).

## 4. Diseño detallado

### 4.1 Cifrado autenticado ChaCha20-Poly1305 (RFC 8439) y rotación de claves

- **ChaCha20**: quarter-round, matriz 4×4 de 32 bits, 20 rondas (10 dobles), clave de 256 bits, nonce de 96 bits, contador de 32 bits.
- **Poly1305**: MAC sobre `2^130 - 5` usando aritmética exacta en limbs de 26/64 bits (sin `u256` externo), clamping RFC 8439, construcción AEAD con AAD + padding a 16 bytes + longitudes LE.
- **`KeyRing`**: almacena `(key_id: u32, key: [u8; 32])` activo + clave previa durante ventana de gracia; `seal(aad, plaintext)` cifra con la clave activa y prefija `[key_id: 4][nonce: 12][ciphertext][tag: 16]`; `open(aad, sealed)` autentica y descifra aceptando clave activa o previa, rechazando cualquier bit alterado con `CryptoError::AuthFailed`.
- Se integra sobre `WireFrame` (`flags & WIRE_FLAG_ENCRYPTED`) usando los 36 bytes de header como **AAD** (autentica `from`, `to`, `seq`, `kind` contra manipulación en tránsito).

### 4.2 Gossip sin DNS + Phi-Accrual Failure Detector

- Cada nodo arranca con solo 1–2 direcciones semilla (`SocketAddr`) y propaga `PeerInfo { node_id, addr, state, incarnation }` mediante rondas `MsgKind::Gossip`.
- Regla de resolución de estado: mayor `incarnation` gana; a igual `incarnation`, `Dead > Suspect > Alive`; si un nodo recibe un rumor `Suspect` sobre sí mismo, incrementa su propia `incarnation` y responde `Alive` (refutación SWIM).
- **`PhiAccrualDetector`**: mantiene las últimas `W` muestras de intervalos entre heartbeats (`mean`, `variance`), calcula `φ(now)` mediante la cola exponencial/normal aproximada (`-log10(exp(-Δ / mean))` o complemento gaussiano `erfc` propio) y marca `Suspect` cuando `φ >= threshold` (por defecto `8.0`)!

### 4.3 Anti-Entropy (Merkle Tree), Hinted Handoff y Read Repair

- **`MerkleTree`**: divide el espacio ordenado de claves en cubetas hoja (`hash(key, value)`), construye árbol binario hasta `root_hash`. Dos nodos comparan primero `root_hash` (O(1)) y solo descienden por subárboles que difieren (`diff_keys`) para reparar únicamente las claves divergentes.
- **`HintedHandoff`**: cuando un nodo destino está caído/particionado, las escrituras destinadas a él se encolan como *hints* acotados `(target, key, value, version)` y se reproducen automáticamente al recuperarse.
- **`ReadRepair`**: al leer una clave desde múltiples réplicas con `(value, ts)`, elige la versión más reciente (`max ts`) y emite escrituras de reparación hacia las réplicas rezagadas.

### 4.4 Clúster real TCP + `michi chaos`

- `michi chaos --nodes 3 --seed 42 [--rounds 40]`:
  1. Levanta 3 nodos reales sobre sockets TCP (`127.0.0.1:0`) con `WalRaftStore` en disco real, transporte cifrado `ChaCha20-Poly1305` y gossip de descubrimiento.
  2. Ejecuta carga de escrituras/lecturas linealizables mientras inyecta nemesis reales:
     - **Kill + restart** de nodos (cerrando/reabriendo su `WalRaftStore` real en disco).
     - **Partición TCP** del líder → failover a nuevo líder → sanado.
     - **Rotación de claves** `KeyRing::rotate()` en vivo sin perder conectividad.
     - **Divergencia inducida** reparada por Merkle anti-entropy + hinted handoff + read repair.
     - **Verificación de linealizabilidad** con `michi_verify::check_kv` + las 5 invariantes de Raft.

## 5. Criterios de aceptación verificables

- Tests unitarios:
  1. **Vectores oficiales RFC 8439** exactos para ChaCha20, Poly1305 y AEAD ChaCha20-Poly1305, más rechazo de tag/ciphertext/AAD alterados y rotación de claves en `KeyRing`.
  2. **Gossip**: convergencia en clúster de 5 nodos desde un único nodo semilla y refutación de `Suspect` por `incarnation`.
  3. **Phi-Accrual**: `φ` bajo bajo heartbeats regulares, `φ >= 8.0` tras silencio prolongado.
  4. **Merkle + Hinted Handoff + Read Repair**: detección mínima de claves divergentes, drenado de hints al reconectar y reparación de réplica obsoleta.
  5. **Clúster TCP real**: 3 nodos sobre sockets reales con `WalRaftStore` en disco + cifrado + kills + particiones + 0 violaciones de invariantes/linealizabilidad.
- **Comando de demostración (cierre de `v1.0`)**:
  ```
  cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
  ```
  Debe imprimir `violations=0 linearizable=true encrypted_frames=... key_rotations=... gossip_converged=true phi_detected=true merkle_repaired=... hints_replayed=... read_repairs=... status: OK`.

## 6. Fuera de alcance

- Sharding multi-rango, split/merge online, 2PC/Percolator y HLC (→ **Ciclo E: S17–S19**).
- SQL completo con optimizador por costos y protocolo Postgres (→ **Ciclo E: S20–S21**).
