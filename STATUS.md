# STATUS — Michi DB

- Último slice cerrado: **S17** (inicio de **Ciclo E** — **RFC-0005 Implemented**)
- Seed del último fallo: ninguno (128 tests verdes)
- Siguiente slice: **S18** — 2PC + Percolator + HLC + índices secundarios globales + quórums flexibles: **RFC-0006 propuesto** en `rfcs/0006-s18-distributed-txns-2pc-hlc.md` (esperando aprobación para implementar)
- Entrada de S18: S17 verde + aprobación de `rfcs/0006-s18-distributed-txns-2pc-hlc.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s16`.
- **Autoría de commits**: `Omar Palomares <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- shard --seed 42 --ops 1000
```

```
seed=42 ops=1000 shards=8 splits=14 merges=7 replica_moves=9 leader_transfers=4 imbalance=(1,1) stale_epoch_caught=true invariants_ok=true verified=true
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
cargo run --release -p michi-cli --bin michi -- raft --membership --seed 42
cargo run --release -p michi-cli --bin michi -- raft --chaos --seed 42 --seeds 200
cargo run --release -p michi-cli --bin michi -- shell --demo
cargo run --release -p michi-cli --bin michi -- txn --verify --seed 42 --cases 200
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
```

## Arquitectura actual

Workspace con **13 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql`, `michi-net`, `michi-raft`, `michi-shard` y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001..0005 (`Implemented`), RFC-0006 (`Proposed` para S18).
- Documentación completa en `README.md` y `docs/`.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
