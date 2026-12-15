# STATUS — Michi DB

- Último slice cerrado: **S7** (**Ciclo B / `v0.1` completo**)
- Seed del último fallo: ninguno (80 tests verdes)
- Siguiente slice: **S8** — MVCC + TSO + snapshot isolation (crate nuevo `michi-txn`, inicio de **Ciclo C**)
- Entrada de S8: S7 verde y los comandos de abajo funcionando

## Comandos de demostración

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
cargo run --release -p michi-cli --bin michi -- storage --seed 42 --ops 500
```

```
seed=42 ops=500 batches=288 fsyncs=182 replayed=500 live_keys=47 torn_truncated=41 second_replay=501 verified=true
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

```
cargo run --release -p michi-cli --bin michi -- wal
```

Debe imprimir `simd=true`, `raw_syscalls=true` con `fsynced=true`, `readback_matches=true` y `status: OK`.

Golden (regenerables con el propio binario):

```
cargo run --release -p michi-cli --bin michi -- verify --render --seed 42
cargo run --release -p michi-cli --bin michi -- verify --report --seed 42 --cases 100
cargo run --release -p michi-cli --bin michi -- wal --render
```

## Arquitectura actual

Workspace con 8 crates: `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits` (→ `michi-core`), `michi-verify` (→ `michi-core`, `michi-rng`), `michi-sim` (→ `michi-core`, `michi-rng`, `michi-traits`), `michi-storage` (→ `michi-rng`, `michi-wal`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos; solo dependencias `path` internas.

## Notas

- **Hito `v0.1` alcanzado** (Ciclo A + Ciclo B cerrados, tag `v0.1.0` listo).
- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz` y la copia anterior se archiva como `michi-db-git-s<N>.tar.gz`.
- Pendiente: crear el repo remoto en GitHub (requiere `gh auth login`).
