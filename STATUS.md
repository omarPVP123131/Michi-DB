# STATUS — Michi DB

- Último slice cerrado: **S19** (**RFC-0007 Implemented**)
- Seed del último fallo: ninguno (134 tests verdes)
- Siguiente slice: **S20** — SQL completo (catálogo, binder, tipos exactos `Decimal`, `JOIN`, CTEs, *window functions*, UDFs y migraciones): **RFC-0008 propuesto** en `rfcs/0008-s20-full-sql-catalog-exact-types.md` (esperando aprobación para implementar)
- Entrada de S20: S19 verde + aprobación de `rfcs/0008-s20-full-sql-catalog-exact-types.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s18`.
- **Autoría de commits**: `Omar Palomares <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- shard --geo --seed 42
```

Debe imprimir `regions=3 local_reads=3 remote_reads=1 follower_reject_ok=true crdt_laws_ok=true escrow_budget=1000 escrow_invariant_ok=true` y `status: OK`.

```
cargo run --release -p michi-cli --bin michi -- shard --txns --seed 42
cargo run --release -p michi-cli --bin michi -- shard --seed 42 --ops 1000
cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
cargo run --release -p michi-cli --bin michi -- raft --chaos --seed 42 --seeds 200
cargo run --release -p michi-cli --bin michi -- shell --demo
cargo run --release -p michi-cli --bin michi -- txn --verify --seed 42 --cases 200
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
```

## Arquitectura actual

Workspace con **13 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql`, `michi-net`, `michi-raft`, `michi-shard` y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001..0007 (`Implemented`), RFC-0008 (`Proposed` para S20).
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
