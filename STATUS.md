# STATUS — Michi DB

- Último slice cerrado: **S20** (**RFC-0008 Implemented**)
- Seed del último fallo: ninguno (136 tests verdes)
- Siguiente slice: **S21** — optimizador por costos, ejecución vectorizada, `EXPLAIN (ANALYZE, TRACE)`, wire protocol Postgres v3 y YCSB/TPC-C (**cierre de Ciclo E**): **RFC-0009 propuesto** en `rfcs/0009-s21-optimizer-vectorized-pgwire.md`
- Entrada de S21: S20 verde + aprobación de `rfcs/0009-s21-optimizer-vectorized-pgwire.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s19`.
- **Autoría de commits**: `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>` (toda la historia unificada).

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- shell --sql-full
```

Debe imprimir tabla con `UPPER`, `TAX`, `ROW_NUMBER`, `SUM OVER`, más `migrations=2 idempotent_rerun=0 decimal_exact=true join_ok=true cte_window_ok=true udf_ok=true binder_err_ok=true` y `status: OK`.

```
cargo run --release -p michi-cli --bin michi -- shard --geo --seed 42
cargo run --release -p michi-cli --bin michi -- shard --txns --seed 42
cargo run --release -p michi-cli --bin michi -- shard --seed 42 --ops 1000
cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
cargo run --release -p michi-cli --bin michi -- raft --chaos --seed 42 --seeds 200
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
```

## Arquitectura actual

Workspace con **13 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal`, `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql`, `michi-net`, `michi-raft`, `michi-shard` y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001..0008 (`Implemented`), RFC-0009 (`Proposed` para S21).
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
