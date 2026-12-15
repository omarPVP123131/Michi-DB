# STATUS — Michi DB

- Último slice cerrado: **S8** (inicio de **Ciclo C**)
- Seed del último fallo: ninguno (87 tests verdes)
- Siguiente slice: **S9** — SSI + wait-for graph + detección de deadlocks + `AS OF` + GC de versiones (crate `michi-txn`)
- Entrada de S9: S8 verde y los comandos de abajo funcionando

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- txn --seed 42 --txns 300
```

```
seed=42 txns=300 committed=269 conflicts=62 aborted=95 invariant_sum=100000 replay_txns=268 snapshot_ok=true si_write_skew_observed=true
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
cargo run --release -p michi-cli --bin michi -- lsm --seed 42 --ops 1200
```

```
seed=42 ops=1200 flushes=49 compactions=23 levels=[1, 2, 2] bloom_skips=1264 tombstones_dropped=144 live_keys=139 corruption_caught=true verified=true
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- sim --seed 42 --steps 10000 --nodes 3
```

```
seed=42 steps=10000 nodes=3 digest=847f8211f0ad9cd7 dropped=552
```

```
cargo run --release -p michi-cli --bin michi -- verify --seed 42
```

Debe imprimir `accepted=100 violations=100 minimal=100`, los 4 mutantes `caught` y `status: OK`.

## Arquitectura actual

Workspace con 9 crates: `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits` (→ `michi-core`), `michi-verify` (→ `michi-core`, `michi-rng`), `michi-sim` (→ `michi-core`, `michi-rng`, `michi-traits`), `michi-storage` (→ `michi-rng`, `michi-wal`), `michi-txn` (→ `michi-rng`, `michi-wal`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos; solo dependencias `path` internas.

## Notas

- Hito `v0.1.0` etiquetado y verificado.
- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz` y la copia anterior se archiva como `michi-db-git-s<N>.tar.gz`.
- Pendiente: crear el repo remoto en GitHub (requiere `gh auth login`).
