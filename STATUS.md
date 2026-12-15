# STATUS — Michi DB

- Último slice cerrado: **S12** (inicio de **Ciclo D → `v1.0`**)
- Seed del último fallo: ninguno (108 tests verdes)
- Siguiente slice: **S13** — Raft (`michi-raft`): **RFC-0001 propuesto** en `rfcs/0001-s13-raft-consensus.md` (esperando aprobación para implementar)
- Entrada de S13: S12 verde + aprobación de `rfcs/0001-s13-raft-consensus.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tag `v0.1.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s11`.
- **Autoría de commits**: `Omar Palomares <119919033+omarPVP123131@users.noreply.github.com>` (sin nombres genéricos).

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- net
```

```
nodes=3 frames_sent=6 tcp_delivered=6 partitioned_drops=2 backpressure_hits=2 corrupt_rejected=2 real_clock_ok=true real_storage_ok=true
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- shell --demo
cargo run --release -p michi-cli --bin michi -- txn --verify --seed 42 --cases 200
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
cargo run --release -p michi-cli --bin michi -- sim --seed 42 --steps 10000 --nodes 3
```

## Arquitectura actual

Workspace con 11 crates: `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits` (→ `michi-core`), `michi-verify` (→ `michi-core`, `michi-rng`), `michi-sim` (→ `michi-core`, `michi-rng`, `michi-traits`), `michi-storage` (→ `michi-rng`, `michi-wal`), `michi-txn` (→ `michi-rng`, `michi-wal`, `michi-verify`), `michi-sql` (→ `michi-txn`), `michi-net` (→ `michi-core`, `michi-traits`, `michi-wal`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos; solo dependencias `path` internas.

## Notas

- **Regla 8 (RFC-first)**: desde S13 cada slice se diseña en `rfcs/` antes de implementarse.
- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- **Drive siempre**: al cerrar cada hito se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
