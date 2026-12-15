# STATUS — Michi DB

- Último slice cerrado: **S12** (inicio de **Ciclo D → `v1.0`**)
- Seed del último fallo: ninguno (108 tests verdes)
- Siguiente slice: **S13** — Raft: elección, log, `term/vote` persistentes, snapshots y read leases (crate nuevo `michi-raft`)
- Entrada de S13: S12 verde y los comandos de abajo funcionando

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
```

Debe mostrar SQL resaltado con ANSI, `EXPLAIN` con `RangeScan`, tabla ASCII tras reapertura del WAL y `status: OK`.

```
cargo run --release -p michi-cli --bin michi -- txn --verify --seed 42 --cases 200
```

```
seed=42 cases=200 si_violations=50 si_min_ce=2 ssi_violations=0 ssi_aborts=90 write_skew(SI=FAIL,SSI=PASS) fekete_ro(SI=FAIL,SSI=PASS)
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
```

```
seed=42 kills=10000 faults_injected=2965 confirmed_ops=22039 flushes=3680 compactions=1093 corruption_detected=200/200 losses=0 corrupt_reads=0
verdict: 0 pérdidas, 0 lecturas corruptas
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- sim --seed 42 --steps 10000 --nodes 3
```

```
seed=42 steps=10000 nodes=3 digest=847f8211f0ad9cd7 dropped=552
```

## Arquitectura actual

Workspace con 11 crates: `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits` (→ `michi-core`), `michi-verify` (→ `michi-core`, `michi-rng`), `michi-sim` (→ `michi-core`, `michi-rng`, `michi-traits`), `michi-storage` (→ `michi-rng`, `michi-wal`), `michi-txn` (→ `michi-rng`, `michi-wal`, `michi-verify`), `michi-sql` (→ `michi-txn`), `michi-net` (→ `michi-core`, `michi-traits`, `michi-wal`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos; solo dependencias `path` internas.

## Notas

- **Ciclos A, B (`v0.1.0`) y C cerrados.** En curso: **Ciclo D → `v1.0`**.
- Llave SSH Ed25519 generada fuera del repo (`/home/user/workspace/.ssh/michi_ed25519`, nunca versionada) lista para push a GitHub en cuanto se cree el repo.
- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz` y la copia anterior se archiva como `michi-db-git-s<N>.tar.gz`.
