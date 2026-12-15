# STATUS — Michi DB

- Último slice cerrado: **S13** (**RFC-0001 Implemented**)
- Seed del último fallo: ninguno (112 tests verdes)
- Siguiente slice: **S14** — simulador determinista de caos Raft: **RFC-0002 propuesto** en `rfcs/0002-s14-chaos-simulator.md` (esperando aprobación para implementar)
- Entrada de S14: S13 verde + aprobación de `rfcs/0002-s14-chaos-simulator.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tag `v0.1.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s12`.
- **Autoría de commits**: `Omar Palomares <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- raft --seed 42
```

```
seed=42 nodes=5 leader=5->1 term=8 committed=14 snapshot_installed=true lease_ok=true read_index_ok=true wal_persist=true invariant_checks=292 invariants_ok=true
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- net
cargo run --release -p michi-cli --bin michi -- shell --demo
cargo run --release -p michi-cli --bin michi -- txn --verify --seed 42 --cases 200
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
cargo run --release -p michi-cli --bin michi -- sim --seed 42 --steps 10000 --nodes 3
```

## Arquitectura actual

Workspace con 12 crates: `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits` (→ `michi-core`), `michi-verify` (→ `michi-core`, `michi-rng`), `michi-sim` (→ `michi-core`, `michi-rng`, `michi-traits`), `michi-storage` (→ `michi-rng`, `michi-wal`), `michi-txn` (→ `michi-rng`, `michi-wal`, `michi-verify`), `michi-sql` (→ `michi-txn`), `michi-net` (→ `michi-core`, `michi-traits`, `michi-wal`), `michi-raft` (→ `michi-core`, `michi-rng`, `michi-traits`, `michi-wal`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos; solo dependencias `path` internas.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001 (`Implemented`), RFC-0002 (`Proposed` para S14).
- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
