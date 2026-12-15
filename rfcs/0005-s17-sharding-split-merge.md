# RFC-0005: Sharding por Rango/Hash, Split/Merge en Caliente y Rebalanceo Online (`michi-shard`) — S17

- **Estado**: Implemented
- **Slice**: S17 (Inicio de **Ciclo E · Escala y lenguaje completo**)
- **Crate(s)**: `michi-shard` (nuevo), `michi-cli`
- **Autor**: Omar Palomares
- **Fecha**: 2026-12-15

## 1. Resumen

Introducir **particionamiento horizontal (sharding)** sobre múltiples grupos/tablets en un crate nuevo `michi-shard` (sin dependencias externas). Soporta particionamiento por **rango ordenado** y por **hash consistente**, enrutamiento determinista de claves (`Router`), **split** en caliente de tablets calientes, **merge** de tablets adyacentes subutilizadas y **rebalanceo online** de réplicas entre nodos sin detener lecturas ni escrituras y sin perder una sola clave.

## 2. Motivación y relación con el Norte

Hasta `v1.0` (Ciclo D), todo el conjunto de datos vive dentro de un único grupo de consenso Raft, lo que limita el throughput y el tamaño del dataset a un solo grupo. S17 rompe el techo de un solo grupo dividiendo el espacio de claves en **tablets** independientes — cada uno replicable por su propio grupo Raft — preparando el terreno para transacciones distribuidas multi-shard (2PC + Percolator + HLC en **S18**).

## 3. Arquitectura y grafo de dependencias

```
michi-shard  →  michi-core, michi-rng, michi-wal
michi-cli    →  ... + michi-shard
```

- Estrictamente acíclico; **cero dependencias externas**.
- Cada tablet (`ShardId`) posee un rango semiabierto `[start_key, end_key)` (`None` = `-∞` / `+∞`), una época monotónica `epoch: u64`, una lista de réplicas `replicas: Vec<NodeId>` (con un `leader: NodeId`) y un mapa KV propio.

## 4. Diseño detallado

### 4.1 Estrategias de particionamiento (`PartitionScheme`)

- **Range**: el espacio de claves `(-∞, +∞)` se particiona en rangos contiguos y disjuntos `[start, end)`. Búsqueda O(log S) por `partition_point`. Soporta scans ordenados eficientes.
- **Hash**: enruta cada clave mediante `xxhash64(key, 0) % num_buckets` (o *consistent hashing* sobre un anillo de 64 bits con vnodes) para distribución uniforme ante claves secuenciales calientes.

### 4.2 Split en caliente (`split_tablet`)

- Cuando un tablet supera `split_threshold_keys` (o se solicita `split(shard_id, split_key)`):
  1. Selecciona la clave mediana del tablet como `split_key`.
  2. Crea dos tablets hijos `[start, split_key)` y `[split_key, end)` con `epoch + 1`, transfiriendo las claves de forma exacta y atómica.
  3. Actualiza la tabla de enrutamiento (`RouteTable`) incrementando `route_version`; peticiones con `epoch` viejo reciben `ShardError::StaleEpoch` y re-enrutan automáticamente.

### 4.3 Merge en caliente (`merge_tablets`)

- Cuando dos tablets adyacentes (`left.end == right.start`) caen por debajo de `merge_threshold_keys`:
  1. Fusiona `[left.start, left.end)` + `[right.start, right.end)` en un único tablet `[left.start, right.end)` con `epoch = max(left.epoch, right.epoch) + 1`.
  2. Elimina los tablets viejos del `RouteTable` de forma atómica sin perder claves.

### 4.4 Rebalanceo online (`rebalance`)

- Dado un conjunto de nodos físicos `N` y factor de replicación `RF` (p. ej. `RF = 3` sobre 5 nodos):
  - Mide la carga de tablets/líderes por nodo (`imbalance = max_load - min_load`).
  - Mientras `imbalance > 1`, migra una réplica o transfiere liderazgo desde el nodo más cargado al menos cargado, verificando en cada paso que todos los tablets mantienen exactamente `RF` réplicas distintas y un líder válido.

## 5. Invariantes de seguridad

1. **Full Keyspace Coverage**: los rangos de todos los tablets activos siempre particionan `(-∞, +∞)` sin huecos ni solapamientos.
2. **Zero Key Loss / Zero Duplication**: el conjunto global de `(key, value)` antes y después de cualquier secuencia de `split`, `merge` y `rebalance` bajo carga es **idéntico** al `BTreeMap` de referencia.
3. **Replication Factor**: cada tablet conserva `RF` réplicas distintas y su líder pertenece a `replicas`.
4. **Epoch Monotonicity**: toda mutación de topología incrementa `route_version` y `tablet.epoch`.

## 6. Criterios de aceptación verificables

- Tests unitarios en `michi-shard`:
  1. Particionamiento Range y Hash (distribución uniforme de 1.000 claves sobre 8 shards).
  2. Splits automáticos y manuales bajo carga aleatoria comparados contra `BTreeMap` de referencia.
  3. Merges de tablets adyacentes + detección de `StaleEpoch`.
  4. Rebalanceo online de 12 tablets en 5 nodos (RF=3) reduciendo desbalance a `<= 1` sin perder ninguna clave.
- **Comando de demostración**:
  ```
  cargo run --release -p michi-cli --bin michi -- shard --seed 42 --ops 1000
  ```
  Debe ejecutar 1.000 operaciones con splits automáticos, merges y rebalanceo online sobre 5 nodos (RF=3) verificando cobertura total del espacio de claves, `imbalance<=1`, `verified=true` y `status: OK`.

## 7. Fuera de alcance

- Transacciones distribuidas multi-shard (2PC + Percolator + HLC + índices globales → **S18**).
- Geo-particionamiento, follower reads y CRDTs (→ **S19**).
