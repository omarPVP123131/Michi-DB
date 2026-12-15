# STATUS — Michi DB

- Último slice cerrado: **S16** (**Ciclo D / `v1.0.0` completo — RFC-0004 Implemented**)
- Seed del último fallo: ninguno (125 tests verdes)
- Siguiente slice: **S17** — sharding rango/hash, split/merge en caliente y rebalanceo online (**inicio de Ciclo E**): **RFC-0005 propuesto** en `rfcs/0005-s17-sharding-split-merge.md` (esperando aprobación para implementar)
- Entrada de S17: S16 verde (`v1.0.0`) + aprobación de `rfcs/0005-s17-sharding-split-merge.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s15`.
- **Autoría de commits**: `Omar Palomares <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
```

Debe imprimir `violations=0 linearizable=true encrypted_frames=... key_rotations=2 gossip_converged=true phi_detected=true kills=1 restarts=1 partitions=1 merkle_repaired=2 hints_replayed=1 read_repairs=2` y `status: OK`.

```
cargo run --release -p michi-cli --bin michi -- raft --membership --seed 42
cargo run --release -p michi-cli --bin michi -- raft --chaos --seed 42 --seeds 200
cargo run --release -p michi-cli --bin michi -- raft --seed 42
cargo run --release -p michi-cli --bin michi -- net
cargo run --release -p michi-cli --bin michi -- shell --demo
cargo run --release -p michi-cli --bin michi -- txn --verify --seed 42 --cases 200
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
cargo run --release -p michi-cli --bin michi -- sim --seed 42 --steps 10000 --nodes 3
```

## Arquitectura actual

Workspace con 12 crates: `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits` (→ `michi-core`), `michi-verify` (→ `michi-core`, `michi-rng`), `michi-sim` (→ `michi-core`, `michi-rng`, `michi-traits`), `michi-storage` (→ `michi-rng`, `michi-wal`), `michi-txn` (→ `michi-rng`, `michi-wal`, `michi-verify`), `michi-sql` (→ `michi-txn`), `michi-net` (→ `michi-core`, `michi-rng`, `michi-traits`, `michi-wal`), `michi-raft` (→ `michi-core`, `michi-rng`, `michi-traits`, `michi-wal`, `michi-verify`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos; solo dependencias `path` internas.

## Notas

- **Hito `v1.0.0` alcanzado** (Ciclos A, B, C y D cerrados, tag `v1.0.0` publicado).
- **Regla 8 (RFC-first)**: RFC-0001..0004 (`Implemented`), RFC-0005 (`Proposed` para S17).
- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
