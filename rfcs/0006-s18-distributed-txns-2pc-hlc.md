# RFC-0006: Transacciones Distribuidas Multi-Shard (2PC + Percolator + HLC + Índices Globales) — S18

- **Estado**: Implemented
- **Slice**: S18 (Ciclo E · Escala y lenguaje completo)
- **Crate(s)**: `michi-shard`, `michi-cli`
- **Autor**: Omar Palomares
- **Fecha**: 2026-12-15

## 1. Resumen

Extender `michi-shard` con **transacciones distribuidas atómicas multi-shard** combinando **Hybrid Logical Clocks (HLC)**, el protocolo **Percolator** (2PC descentralizado con *primary lock* como punto único de commit atómico, sin coordinador único bloqueante), **índices secundarios globales** actualizados atómicamente en la misma transacción, y **quórums flexibles** (`R + W > N`).

## 2. Motivación y relación con el Norte

Con S17 el espacio de claves ya vive repartido en múltiples tablets con splits, merges y rebalanceo. Pero una transferencia entre dos cuentas ubicadas en tablets distintos necesita **atomicidad global** (todo o nada incluso si falla el coordinador a mitad del commit) y **orden causal distribuido** sin depender de un reloj NTP externo.

## 3. Arquitectura y grafo de dependencias

Sin nuevos crates ni dependencias externas:

```
michi-shard  →  michi-core, michi-rng, michi-wal
```

Nuevos módulos en `crates/michi-shard`:
- `src/hlc.rs` — **Hybrid Logical Clock (Kulkarni et al. 2014)**: `(physical_ms: u64, logical: u32)`, `now(wall_ms)`, `receive(wall_ms, remote_hlc)` garantizando monotonicidad causal incluso bajo *clock skew* o saltos hacia atrás del reloj físico.
- `src/percolator.rs` — **2PC / Percolator** multi-shard con locks por clave (`Lock { primary_key, start_ts, ttl }`), columnas MVCC (`data`, `write`, `lock`), fase 1 **Prewrite** en todos los shards participantes, fase 2 **Commit del Primary** (punto único de atomicidad) + commit asíncrono de secundarios + **recovery** de locks expirados (roll-forward si primary committed, roll-back si no!).
- `src/gsi.rs` — **Global Secondary Indexes** (`idx:<index_name>:<val>:<pk>`) mantenidos atómicamente en la misma transacción Percolator multi-shard + **Flexible Quorums** (`QuorumPolicy { n, r, w }` verificando `r + w > n` para consistencia fuerte o `r + w <= n` para eventual).

## 4. Invariantes de seguridad

1. **HLC Causal Monotonicity**: si evento `A → B`, entonces `hlc(A) < hlc(B)` incluso con *clock skew* negativo.
2. **Distributed Atomicity (All-or-Nothing)**: si el coordinador muere tras prewrite (antes de commit del primary), todos los locks secundarios se revierten; si muere después de commit del primary, todos los secundarios hacen *roll-forward* y la transacción completa es visible.
3. **Global Secondary Index Consistency**: una consulta por índice secundario siempre devuelve exactamente las claves primarias cuyo valor actual coincide, sin entradas huérfanas.
4. **Quorum Intersection**: con `R + W > N`, toda lectura intersecta al menos una réplica del último quórum de escritura.

## 5. Criterios de aceptación verificables

- Tests unitarios:
  1. `Hlc` bajo saltos de reloj hacia atrás y recepción de timestamps remotos adelantados.
  2. Percolator 2PC multi-shard con transferencias atómicas cruzando ≥3 shards, conflicto de prewrite, crash **antes** del commit del primary (rollback completo) y crash **después** del commit del primary (roll-forward completo).
  3. Índice secundario global consistente tras `PUT`, overwrite y `DELETE` multi-shard.
  4. Quórums flexibles (`R + W > N`).
- **Comando de demostración**:
  ```
  cargo run --release -p michi-cli --bin michi -- shard --txns --seed 42
  ```
  Debe ejecutar transferencias atómicas multi-shard con fallas inyectadas antes/después del primary commit, verificar conservación exacta del invariante global, consistencia del índice secundario global, HLC causal y `status: OK`.

## 6. Fuera de alcance

- Geo-particionamiento, *follower reads*, multi-región y CRDTs/escrow (→ **S19**).
