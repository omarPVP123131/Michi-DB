# RFC-0001: Consenso Raft (`michi-raft`) — S13

- **Estado**: Implemented
- **Slice**: S13 (Ciclo D → `v1.0`)
- **Crate(s)**: `michi-raft` (nuevo), `michi-cli`
- **Autor**: Omar Palomares
- **Fecha**: 2026-12-15

## 1. Resumen

Diseñar e implementar el núcleo de consenso **Raft** en un crate nuevo `michi-raft`, implementando `michi_traits::Consensus` sin dependencias externas. Incluye elección de líder con timeouts aleatorizados por `Pcg32`, replicación de log con *log matching* y truncado de conflictos, estado persistente (`current_term`, `voted_for`, entradas de log y metadatos de snapshot) protegido con CRC32C vía `michi-wal`, instalación de snapshots y lecturas linealizables mediante **ReadIndex / Read Leases**.

## 2. Motivación y relación con el Norte

Hasta S12, Michi DB tiene almacenamiento durable en un nodo (`v0.1.0`), transacciones SSI verificadas formalmente y transporte TCP propio (`michi-net`), pero sigue siendo un solo nodo. S13 introduce replicación tolerante a fallas de parada (*crash-fault tolerant*) sobre quórum (`2f + 1` nodos) desacoplada del I/O: el **mismo código de Raft** correrá sobre `SimNetwork` (en S14 para miles de semillas deterministas de caos) y sobre `TcpNetwork` (en S16 para el clúster real de procesos).

## 3. Arquitectura y grafo de dependencias

```
michi-raft  →  michi-core, michi-rng, michi-traits, michi-wal
michi-cli   →  ... + michi-raft
```

- Estrictamente acíclico; **cero crates de terceros**.
- `RaftNode` es una máquina de estados **pura orientada a eventos** (`tick(now)` y `receive(Delivery, now)` devuelven `Vec<Delivery>` salientes), cumpliendo `michi_traits::Consensus`.
- La persistencia dura se inyecta tras un trait `RaftStore` con dos implementaciones:
  - `MemoryRaftStore` (para simulación determinista rápida en S13/S14).
  - `WalRaftStore` (sobre `michi_wal::RawFile` + CRC32C + `fsync` real antes de responder cualquier RPC).

## 4. Diseño detallado

### 4.1 Estado persistente (debe persistirse antes de responder RPCs)

- `current_term: u64`
- `voted_for: Option<NodeId>`
- `log: Vec<LogEntry>` (`index: u64`, `term: u64`, `command: Vec<u8>`)
- `snapshot_meta: SnapshotMeta` (`last_included_index: u64`, `last_included_term: u64`, `data: Vec<u8>`)

### 4.2 Estado volátil

- Todos los nodos: `role: ConsensusRole`, `leader_id: Option<NodeId>`, `commit_index: u64`, `last_applied: u64`, `election_deadline: Tick`, `heartbeat_deadline: Tick`.
- Solo líder: `next_index: BTreeMap<NodeId, u64>`, `match_index: BTreeMap<NodeId, u64>`, `lease_acks: BTreeMap<NodeId, Tick>`, `lease_until: Tick`, `pending_reads: Vec<ReadIndexReq>`.

### 4.3 Elección de líder

- Timeout de elección aleatorizado con `Pcg32` en `[election_min, election_max]` ticks (por defecto `[10, 20]`, heartbeat cada `3` ticks).
- Al vencer `election_deadline`: incrementa `current_term`, pasa a `Candidate`, vota por sí mismo, persiste `(term, voted_for)` y envía `RequestVote` a todos los peers.
- Regla de concesión de voto: solo si `req.term >= current_term`, `(voted_for.is_none() || voted_for == Some(req.candidate_id))` y el log del candidato está al menos tan actualizado como el local (`(req.last_log_term, req.last_log_index) >= (local_last_term, local_last_index)`).
- Cualquier RPC recibido con `term > current_term` obliga a bajar inmediatamente a `Follower`, limpiar `voted_for` y persistir el nuevo término.

### 4.4 Replicación de log y regla de commit

- El líder envía `AppendEntries` con `(prev_log_index, prev_log_term, entries, leader_commit)`.
- Si un follower rechaza por desajuste de `prev_log_term`, devuelve `conflict_term` y `conflict_index` para retroceder `next_index` en O(términos) en vez de uno por uno.
- Regla de seguridad de commit de Raft (§5.4.2): el líder solo avanza `commit_index` a `N` si existe una mayoría con `match_index >= N` **y** `log[N].term == current_term`.

### 4.5 Snapshots y compactación del log

- `compact_log(applied_index, snapshot_bytes)`: persiste el snapshot y descarta entradas `<= applied_index` del log, conservando `(last_included_index, last_included_term)` como ancla base.
- Si `next_index[peer] <= snapshot.last_included_index`, el líder envía `InstallSnapshot` en lugar de `AppendEntries`.

### 4.6 Lecturas linealizables: ReadIndex y Read Leases

- **ReadIndex**: el líder registra `read_index = commit_index`, envía una ronda de heartbeats y confirma la lectura en cuanto una mayoría responde en el mismo `term` (garantiza que no fue depuesto por una partición).
- **Read Lease**: mientras una mayoría haya confirmado heartbeats dentro de `now < lease_until` (acotado por `election_min - clock_drift_margin`), el líder puede servir lecturas linealizables locales sin RTT extra; si el lease expira, cae automáticamente a ReadIndex.

## 5. Codificación binaria de RPCs (payload de `MsgKind::Raft`)

Formato compacto en little-endian con varints de `michi-wal`:

| Tag | RPC | Campos |
|---|---|---|
| `1` | `RequestVote` | `term`, `candidate_id`, `last_log_index`, `last_log_term` |
| `2` | `RequestVoteResp` | `term`, `vote_granted (u8)` |
| `3` | `AppendEntries` | `term`, `leader_id`, `prev_log_index`, `prev_log_term`, `leader_commit`, `entries[]` |
| `4` | `AppendEntriesResp` | `term`, `success (u8)`, `match_index`, `conflict_index` |
| `5` | `InstallSnapshot` | `term`, `leader_id`, `last_included_index`, `last_included_term`, `data` |
| `6` | `InstallSnapshotResp` | `term`, `last_included_index` |

El contenedor `michi-net` (`MNET` v1) ya añade doble CRC32C (header + payload), `seq`, `from` y `to`. El estado persistente en `WalRaftStore` reutiliza frames `michi-wal` con CRC32C + `fsync`.

## 6. Invariantes de seguridad

Se implementará un verificador de invariantes `check_raft_invariants(&[RaftNode])` reutilizable en S13 y S14:

1. **Election Safety**: como máximo un líder elegido por término.
2. **Leader Append-Only**: un líder nunca sobrescribe ni borra entradas de su propio log.
3. **Log Matching**: si dos logs tienen una entrada con igual `(index, term)`, todas las entradas anteriores son idénticas.
4. **Leader Completeness**: toda entrada comprometida en un término `T` existe en el log de todo líder de término `> T`.
5. **State Machine Safety**: ningún par de nodos aplica comandos distintos en el mismo índice.

## 7. Modelo de fallas

- **Crash / reinicio de nodo**: al reabrir desde `WalRaftStore`, el nodo recupera `(current_term, voted_for, log, snapshot)` exactos y nunca vota dos veces en el mismo término.
- **Mensajes perdidos, duplicados o reordenados**: todos los RPCs son idempotentes; términos obsoletos se descartan.
- **Partición del líder viejo**: el líder aislado pierde su lease y falla en confirmar ReadIndex; la partición mayoritaria elige nuevo líder en `term + 1`. Al sanar, el líder viejo recibe `term + 1` y baja a `Follower` truncando entradas no comprometidas.

## 8. Criterios de aceptación verificables

- Tests unitarios en `michi-raft`:
  1. Elección limpia de un líder en clúster de 3 y 5 nodos + recuperación de *split vote*.
  2. Replicación de propuestas, avance de `commit_index` y verificación de las 5 invariantes.
  3. Partición del líder -> nuevo líder en mayoría -> sanado -> step-down y truncado de log divergente.
  4. Persistencia de `(term, voted_for, log)` en `WalRaftStore` tras reinicio real en disco.
  5. Compactación + `InstallSnapshot` hacia un follower rezagado que recupera el estado completo.
  6. `ReadIndex` y `ReadLease` bloqueados en líder particionado y servidos en líder válido.
- **Comando de demostración**:
  ```
  cargo run --release -p michi-cli --bin michi -- raft --seed 42
  ```
  Debe simular un clúster de 5 nodos con elección, propuestas, partición + failover de líder, snapshot a follower rezagado, verificación de ReadIndex/leases y las 5 invariantes de Raft con `status: OK`.

## 9. Fuera de alcance (slices siguientes)

- Simulador masivo de caos con miles de semillas y clock skew (→ **S14**).
- Cambios de membership por *joint consensus*, learners y witnesses (→ **S15**).
- Gossip, cifrado ChaCha20-Poly1305 y procesos reales en red (→ **S16**).
