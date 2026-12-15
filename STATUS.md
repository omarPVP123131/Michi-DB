# STATUS — Michi DB

- Último slice cerrado: **S14** (**RFC-0002 Implemented**)
- Seed del último fallo: ninguno (115 tests verdes)
- Siguiente slice: **S15** — Joint Consensus, membership dinámico, learners y witnesses: **RFC-0003 propuesto** en `rfcs/0003-s15-joint-consensus-membership.md` (esperando aprobación para implementar)
- Entrada de S15: S14 verde + aprobación de `rfcs/0003-s15-joint-consensus-membership.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tag `v0.1.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s13`.
- **Autoría de commits**: `Omar Palomares <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- raft --chaos --seed 42 --seeds 200
```

```
seed=42 seeds=200 ticks=70000 checks=70000 violations=0 sent=166508 dropped=27459 dup=4478 partitions=1358 crashes=442 restarts=442 snapshots=923 committed=2127 linearizable=200/200 liveness=200/200 digest=d17bd9fc220d806a
status: OK
```

```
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

- **Regla 8 (RFC-first)**: RFC-0001 (`Implemented`), RFC-0002 (`Implemented`), RFC-0003 (`Proposed` para S15).
- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
