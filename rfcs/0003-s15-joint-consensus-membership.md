# RFC-0003: Joint Consensus, Membership Dinámico, Learners y Witnesses (`michi-raft`) — S15

- **Estado**: Implemented
- **Slice**: S15 (Ciclo D → `v1.0`)
- **Crate(s)**: `michi-raft`, `michi-cli`
- **Autor**: Omar Palomares
- **Fecha**: 2026-12-15

## 1. Resumen

Extender `michi-raft` para soportar **cambios dinámicos de configuración de clúster** sin detener escrituras ni arriesgar *split-brain*, mediante **Joint Consensus** (`C_old → C_old,new → C_new`, Raft §6), más dos roles operativos reales de producción: **Learners** (réplicas no-votantes que reciben el log/snapshots hasta ponerse al día antes de ser promovidas a votantes) y **Witnesses** (árbitros votantes ligeros que participan en elecciones y quórum de commit sin materializar la máquina de estados completa).

## 2. Motivación y relación con el Norte

Un clúster real tiene que poder reemplazar un nodo muerto, escalar de 3 a 5 nodos o reducir de 5 a 3 nodos **bajo carga y sin violar Election Safety**. Un cambio directo `C_old → C_new` permite que dos mayorías disjuntas elijan dos líderes en el mismo término; **Joint Consensus** elimina esa ventana exigiendo mayoría simultánea en `C_old` **y** en `C_new` durante la transición.

## 3. Arquitectura y grafo de dependencias

Sin nuevos crates ni dependencias externas:

```
michi-raft  →  michi-core, michi-rng, michi-traits, michi-wal, michi-verify
```

- Nuevo módulo `crates/michi-raft/src/config.rs` con `ClusterConfig` (`voters`, `next_voters` para estado conjunto `C_old,new`, `learners`, `witnesses`) y verificación de quórum conjunto `has_quorum(acked: &BTreeSet<NodeId>) -> bool`.
- `LogEntry` suma `EntryKind` (`Normal` / `Config(ClusterConfig)`), codificado en `rpc.rs` y persistido en `RaftStore` junto con `Snapshot` (`snapshot.config`).

## 4. Diseño detallado

### 4.1 Modelo de configuración (`ClusterConfig`)

- `voters: BTreeSet<NodeId>` — configuración activa `C_old` (o única `C_new` fuera de transición).
- `next_voters: Option<BTreeSet<NodeId>>` — cuando es `Some(c_new)`, el clúster está en fase **Joint (`C_old,new`)**.
- `learners: BTreeSet<NodeId>` — reciben `AppendEntries` e `InstallSnapshot`, pero **no** votan ni cuentan en quórum (y no inician elecciones al vencer timeouts).
- `witnesses: BTreeSet<NodeId>` — pertenecen a `voters`, votan en elecciones y confirman `AppendEntries` para quórum de commit, pero marcan `witness = true` para no aplicar comandos a una máquina de estados KV local (ahorrando memoria/disco en un tercer sitio árbitro).

### 4.2 Regla de quórum conjunto (`has_quorum`)

- Fuera de transición (`next_voters == None`): mayoría simple en `voters` (`count_in(voters) > voters.len() / 2`).
- En transición (`next_voters == Some(c_new)`): **mayoría en `voters` Y mayoría en `c_new` simultáneamente**!
- Esta regla se aplica uniformemente a:
  1. **Elección de líder** (`votes_received`).
  2. **Avance de `commit_index`** (`match_index`).
  3. **Confirmación de `ReadIndex` y `ReadLease`**.

### 4.3 Protocolo de transición en 2 fases (Raft §6)

1. El líder recibe `propose_config_change(target_voters, learners, witnesses)`:
   - Rechaza si ya hay una transición `next_voters.is_some()` pendiente (solo un cambio en vuelo a la vez).
   - Añade una entrada `EntryKind::Config(C_old,new)` al log y **activa `C_old,new` inmediatamente** al añadirla (no espera a commit; si luego se trunca, revierte a la configuración anterior del log/snapshot).
2. En cuanto `C_old,new` queda comprometida (`commit_index >= joint_index`), el líder propone automáticamente la fase 2: `EntryKind::Config(C_new)` (con `next_voters = None`).
3. En cuanto `C_new` queda comprometida:
   - Si el líder actual **no** pertenece a `C_new` (se removió a sí mismo!), el líder cede el liderazgo inmediatamente (`step_down` a `Follower`) para que `C_new` elija un líder propio.
4. **Flujo seguro de Learners**:
   - `add_learner(node_id)` agrega el nodo a `learners` sin alterar el quórum; el líder replica snapshot + log hasta `match_index >= commit_index`.
   - `promote_learner(node_id)` dispara el cambio de `C_old → C_old,new → C_new` moviendo el nodo de `learners` a `voters` sin degradar disponibilidad durante el *catch-up*.

### 4.4 Reglas para Witnesses

- Un nodo configurado como `witness` participa plenamente en `RequestVote` y `AppendEntries` (persistiendo `term`, `voted_for` y metadatos del log para garantizar durabilidad de quórum), puede conceder votos y confirmar commits, pero:
  - No intenta ganar elecciones si existe un votante completo disponible (o tiene `election_min` mayor / prioridad de elección menor).
  - No almacena ni aplica payload de máquina de estados en `applied` (`applied_entries()` permanece vacío), verificando que un clúster de 2 nodos de datos + 1 witness sobrevive a la caída de 1 nodo de datos.

## 5. Formato binario (compatibilidad en `rpc.rs` y `store.rs`)

- Cada `LogEntry` añade un byte de tipo (`0 = Normal`, `1 = Config`) en `rpc.rs` y `store.rs`; `ClusterConfig` se codifica con varints (`voters[]`, `has_next (u8)`, `next_voters[]`, `learners[]`, `witnesses[]`).
- `Snapshot` incluye `config: ClusterConfig` para que un follower o learner que recibe `InstallSnapshot` herede la topología exacta en `last_included_index`.

## 6. Invariantes de seguridad

1. **Disjoint-Quorum Safety**: durante `C_old,new`, ninguna partición que solo tenga mayoría en `C_old` o solo en `C_new` puede elegir líder ni confirmar entradas.
2. **All 5 Raft Safety Invariants** (Election Safety, Leader Append-Only, Log Matching, Leader Completeness, State Machine Safety) verificadas continuamente en `RaftInvariantTracker` durante cambios 3→5 y 5→3 nodos.
3. **Learner Non-Interference**: la caída o aislamiento de un Learner jamás bloquea elecciones ni commits.
4. **Leader Self-Removal**: cuando el líder se remueve en `C_new`, deja el liderazgo tras comprometer `C_new` y el clúster elige un nuevo líder dentro de `C_new`.

## 7. Modelo de fallas

- **Crash del líder en medio de `C_old,new`**: el nuevo líder elegido bajo `C_old,new` hereda la entrada `C_old,new` y completa automáticamente la fase 2 (`C_new`).
- **Partición durante reconfiguración**: el lado sin doble mayoría no avanza; al sanar, converge sin divergencia.
- **Caída de 1 nodo de datos en topología 2 datos + 1 witness**: el witness mantiene el quórum de 2/3 y permite continuar sirviendo commits.

## 8. Criterios de aceptación verificables

- Tests unitarios en `michi-raft`:
  1. `ClusterConfig::has_quorum` en `C_old` y en `C_old,new` (verifica rechazo cuando falta mayoría en cualquiera de las dos configuraciones).
  2. Escala en vivo **3 → 5 nodos** vía `add_learner` + `promote_learner` bajo propuestas continuas, con 0 violaciones de las 5 invariantes.
  3. Reducción **5 → 3 nodos** incluyendo **remoción del líder actual** → step-down limpio + nueva elección en `C_new`.
  4. Topología **2 votantes + 1 witness**: cae 1 votante de datos, el witness completa el quórum y los commits siguen avanzando sin materializar `applied` en el witness.
  5. Partición durante `C_old,new` → cero *split-brain*.
- **Comando de demostración**:
  ```
  cargo run --release -p michi-cli --bin michi -- raft --membership --seed 42
  ```
  Debe ejecutar el ciclo completo 3 → +learner → promover a 5 → remover líder → reducir a 3 + escenario 2-datos+1-witness con `invariants_ok=true status: OK`.

## 9. Fuera de alcance

- Gossip de descubrimiento automático sin DNS, failure detector phi-accrual, cifrado ChaCha20-Poly1305 y procesos reales en red (→ **S16 / `v1.0`**).
