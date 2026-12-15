# RFC-0002: Simulador determinista de caos Raft (`michi-raft` + `michi-sim`) — S14

- **Estado**: Implemented
- **Slice**: S14 (Ciclo D → `v1.0`)
- **Crate(s)**: `michi-raft`, `michi-cli` (reusando `michi-rng`, `michi-traits`, `michi-verify`)
- **Autor**: Omar Palomares
- **Fecha**: 2026-12-15

## 1. Resumen

Construir un **simulador determinista de caos multi-semilla** para el motor Raft implementado en S13, al estilo FoundationDB / TigerBeetle (*Deterministic Simulation Testing*). Sobre un único event loop con RNG con semilla (`Pcg32`), el simulador inyecta particiones de red (aislamiento de líder, *split-brain* 2-vs-3, particiones asimétricas), retrasos aleatorios, pérdida, duplicación y reordenamiento de paquetes, caídas y reinicios de nodos desde su `RaftStore` persistente, y **clock skew** por nodo — verificando las **5 invariantes de seguridad de Raft** en cada tick y la **linealizabilidad** de propuestas/lecturas en el clúster.

## 2. Motivación y relación con el Norte

S13 demostró que Raft funciona en un escenario dirigido. Pero los bugs reales de consenso aparecen solo bajo combinaciones raras de reordenamiento, crash en medio de una elección, reinicio con estado persistente y desfase de relojes. Probar **cientos o miles de semillas deterministas** convierte cualquier falla rara en un número reproducible (`--seed N`) que se depura en milisegundos.

## 3. Arquitectura y grafo de dependencias

```
michi-raft  →  michi-core, michi-rng, michi-traits, michi-wal, michi-verify
michi-cli   →  ... + michi-raft
```

- Estrictamente acíclico (`michi-verify` solo depende de `michi-core` y `michi-rng`); **cero dependencias externas**.
- Nuevo módulo `crates/michi-raft/src/chaos.rs` que envuelve `RaftNode<MemoryRaftStore>` con un entorno de red/reloj/reinicio adversarial completamente determinista por semilla.

## 4. Diseño detallado

### 4.1 Modelo de red adversarial determinista (`ChaosNetwork`)

Cada `Delivery` saliente se somete a decisiones reproducibles desde `Pcg32`:
- **Particiones**: matriz de enlaces bloqueados `(a, b) -> until_tick` (incluye particiones asimétricas `a -> b` bloqueado mientras `b -> a` pasa!).
- **Pérdida (*drop*)**: probabilidad configurable (p. ej. 5–10% de paquetes descartados).
- **Duplicación**: probabilidad de entregar una copia adicional con delay distinto.
- **Delay y reordenamiento**: retraso aleatorio en `[1, max_delay]` ticks, haciendo que RPCs lleguen fuera de orden.

### 4.2 Fallas de nodo y reinicios (*Crash & Restart*)

- Cada nodo tiene un estado `alive: bool` y su propio `MemoryRaftStore` (que sobrevive al crash!).
- **Crash**: marca `alive = false` (descarta todo estado volátil: rol, `commit_index`, `next_index`, `lease_until`, `pending_reads`, mensajes entrantes).
- **Restart**: reconstruye `RaftNode::new(id, peers, cfg, preserved_store)` desde `PersistentState` (`current_term`, `voted_for`, `log`, `snapshot`) — probando que el nodo jamás vota dos veces en el mismo término ni pierde entradas comprometidas tras reinicio.

### 4.3 Clock skew por nodo

- Cada nodo mantiene un `clock_offset: i64` y tasa de deriva pequeña dentro de una cota configurada (`max_skew_ticks`), alimentando `node.tick(local_now)` y `node.receive(msg, local_now)`.
- Valida que *read leases* acotadas por `lease_margin >= max_skew` nunca sirvan una lectura obsoleta bajo desfase de relojes.

### 4.4 Nemesis y carga de clientes

- Durante cada semilla (`N` ticks, por defecto 400 ticks por semilla en clúster de 5 nodos):
  - Un **cliente determinista** envía propuestas `PUT k=v` al líder conocido y realiza lecturas linealizables (`ReadIndex` / `read_lease_valid`).
  - Un **scheduler de nemesis** alterna períodos de caos (aislar líder, partición 2-3, crash de 1–2 nodos minoritarios, drops/delays) con períodos de recuperación (*healing*) para verificar progreso (*liveness*: commits avanzan al sanar la mayoría).
  - En cada tick se ejecuta `RaftInvariantTracker::verify(&alive_nodes)`.
  - Al final de la semilla se verifica que la historia de operaciones confirmadas sea **linealizable** usando `michi_verify::check_kv`.

### 4.5 Reporte reproducible y fallo mínimo por semilla

- `ChaosReport`:
  - `base_seed`, `seeds_run`, `total_ticks`, `invariant_checks`, `violations`, `failing_seed: Option<u64>`
  - `packets_sent`, `packets_dropped`, `packets_duplicated`, `partitions_injected`, `crashes_injected`, `restarts_done`, `snapshots_compacted`, `entries_committed`, `linearizable_ok`, `digest`.
- Si cualquier semilla falla, el runner se detiene o reporta el `failing_seed` exacto para re-ejecutar con `--seed <failing_seed> --seeds 1`.

## 5. Invariantes verificadas en cada tick

1. **Election Safety** (≤1 líder por término).
2. **Leader Append-Only**.
3. **Log Matching**.
4. **Leader Completeness** (`term >= committed_term`).
5. **State Machine Safety** (ningún par de nodos aplica comandos distintos en el mismo índice).
6. **Liveness tras recuperación**: cada semilla compromete entradas nuevas al sanar la mayoría.
7. **Reproducibilidad**: dos corridas con la misma `base_seed` producen exactamente el mismo `digest` y contadores.

## 6. Criterios de aceptación verificables

- Tests unitarios en `michi-raft::chaos`:
  1. 50 semillas aleatorias con drops, duplicaciones, reordenamiento, particiones, crashes/restarts y clock skew → **0 violaciones de invariantes**.
  2. Determinismo exacto: misma semilla → mismo `digest` y mismos contadores.
  3. Reinicio de nodo tras votar en término `T` nunca otorga un segundo voto a otro candidato en el mismo término `T`.
- **Comando de demostración**:
  ```
  cargo run --release -p michi-cli --bin michi -- raft --chaos --seed 42 --seeds 200
  ```
  Debe ejecutar 200 semillas completas de caos (80.000+ ticks y verificaciones de invariantes) con `violations=0 linearizable=true status: OK` y el mismo `digest` en corridas repetidas.

## 7. Fuera de alcance

- Cambios dinámicos de membership por *joint consensus*, learners y witnesses (→ **S15**).
- Procesos reales en red con gossip, phi-accrual y ChaCha20-Poly1305 (→ **S16**).
