# STATUS — Michi DB

- Último slice cerrado: **S15** (**RFC-0003 Implemented**)
- Seed del último fallo: ninguno (117 tests verdes)
- Siguiente slice: **S16** — clúster real, gossip, phi-accrual, ChaCha20-Poly1305 y anti-entropy (**cierre de Ciclo D / `v1.0`**): **RFC-0004 propuesto** en `rfcs/0004-s16-real-cluster-v1.md` (esperando aprobación para implementar)
- Entrada de S16: S15 verde + aprobación de `rfcs/0004-s16-real-cluster-v1.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tag `v0.1.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s14`.
- **Autoría de commits**: `Omar Palomares <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- raft --membership --seed 42
```

Debe imprimir `learner_catchup=true learner_nonblock=true scale_3to5=true leader_self_remove=true shrink_5to3=true witness_quorum=true witness_zero_applied=true joint_split_safe=true invariants_ok=true` y `status: OK`.

```
cargo run --release -p michi-cli --bin michi -- raft --chaos --seed 42 --seeds 200
cargo run --release -p michi-cli --bin michi -- raft --seed 42
cargo run --release -p michi-cli --bin michi -- net
cargo run --release -p michi-cli --bin michi -- shell --demo
cargo run --release -p michi-cli --bin michi -- txn --verify --seed 42 --cases 200
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
cargo run --release -p michi-cli --bin michi -- sim --seed 42 --steps 10000 --nodes 3
```

## Arquitectura actual

Workspace con 12 crates: `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits` (→ `michi-core`), `michi-verify` (→ `michi-core`, `michi-rng`), `michi-sim` (→ `michi-core`, `michi-rng`, `michi-traits`), `michi-storage` (→ `michi-rng`, `michi-wal`), `michi-txn` (→ `michi-rng`, `michi-wal`, `michi-verify`), `michi-sql` (→ `michi-txn`), `michi-net` (→ `michi-core`, `michi-traits`, `michi-wal`), `michi-raft` (→ `michi-core`, `michi-rng`, `michi-traits`, `michi-wal`, `michi-verify`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos; solo dependencias `path` internas.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001 (`Implemented`), RFC-0002 (`Implemented`), RFC-0003 (`Implemented`), RFC-0004 (`Proposed` para S16 / `v1.0`).
- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
