# STATUS — Michi DB

- Último slice cerrado: **S18** (**RFC-0006 Implemented**)
- Seed del último fallo: ninguno (131 tests verdes)
- Siguiente slice: **S19** — geo-particionamiento, *follower reads*, multi-región y *escrow*/CRDTs: **RFC-0007 propuesto** en `rfcs/0007-s19-geo-follower-reads-crdts.md` (esperando aprobación para implementar)
- Entrada de S19: S18 verde + aprobación de `rfcs/0007-s19-geo-follower-reads-crdts.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s17`.
- **Autoría de commits**: `Omar Palomares <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- shard --txns --seed 42
```

Debe imprimir `shards=6 invariant_sum=100000 crash_rollback=true crash_rollforward=true gsi_ok=true hlc_ok=true quorums_ok=true active_locks=0` y `status: OK`.

```
cargo run --release -p michi-cli --bin michi -- shard --seed 42 --ops 1000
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

- **Regla 8 (RFC-first)**: RFC-0001..0006 (`Implemented`), RFC-0007 (`Proposed` para S19).
- `README.md` incluye bloque explícito de estado, transparencia y alcance honesto.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
