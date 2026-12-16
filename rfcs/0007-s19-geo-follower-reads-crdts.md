# RFC-0007: Geo-Particionamiento, Follower Reads, Multi-Región y Escrow/CRDTs (`michi-shard`) — S19

- **Estado**: Implemented
- **Slice**: S19 (Ciclo E · Escala y lenguaje completo)
- **Crate(s)**: `michi-shard`, `michi-cli`
- **Autor**: Omar Palomares
- **Fecha**: 2026-12-15

## 1. Resumen

Completar la capa de escala distribuida del Ciclo E añadiendo **geo-particionamiento por región** (colocación de líderes y réplicas por zona/región con *pinning* de rangos), **Follower Reads** con *closed timestamps* seguros (lecturas locales en la región más cercana sin RTT al líder remoto), y **contadores/registros libres de conflictos** (*PN-Counter* CRDT, *LWW-Element-Set* y **Escrow** distribuido para preservar invariantes `saldo >= 0` sin coordinación global en cada decremento).

## 2. Motivación y relación con el Norte

En un despliegue multi-región (p. ej. `us-east`, `eu-west`, `latam-south`), ir al líder remoto en cada lectura añade decenas o cientos de milisegundos. Los *follower reads* con *closed timestamps* permiten servir lecturas consistentes localmente en la región del usuario, mientras que *Escrow* y CRDTs permiten convergencia sin conflictos incluso durante particiones entre regiones.

## 3. Diseño detallado

- **Geo-placement (`geo.rs`)**: `Region`, `PlacementRule { prefix, home_region, replica_regions }`, ubicación de líder en `home_region` y medición de latencia local vs cross-region.
- **Follower Reads (`geo.rs`)**: el líder publica periódicamente `closed_ts` (garantizando que ninguna escritura futura tendrá `commit_ts <= closed_ts`); cualquier follower local que haya replicado hasta `closed_ts` sirve lecturas históricas `AS OF <= closed_ts` en 0 RTTs remotos sin violar consistencia.
- **CRDTs y Escrow (`crdt.rs`)**:
  - `PnCounter` (incremento/decremento por nodo + `merge` conmutativo, asociativo e idempotente).
  - `LwwRegister<T>` con desempate por `(HlcTimestamp, NodeId)`.
  - `EscrowQuota`: reparte un presupuesto global `B` entre regiones (`quota[r]`); cada región puede descontar localmente mientras `quota[r] >= amount` garantizando globalmente `sum(used) <= B` sin coordinación cross-region, y solicita transferencia de cuota solo al agotarla.

## 4. Criterios de aceptación verificables

- Tests unitarios: leyes algebraicas de CRDTs (conmutatividad, asociatividad, idempotencia), *follower reads* rechazando `ts > closed_ts` y sirviendo `ts <= closed_ts` localmente, *Escrow* garantizando nunca sobregirar el presupuesto global bajo operaciones concurrentes en 3 regiones.
- **Comando de demostración**: `michi shard --geo --seed 42` con `status: OK`.

## 5. Fuera de alcance

- SQL completo con binder, catálogo, tipos numéricos exactos, CTEs y window functions (→ **S20**).
