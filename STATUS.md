# STATUS — Michi DB

- Último slice cerrado: **S10**
- Seed del último fallo: ninguno (96 tests verdes)
- Siguiente slice: **S11** — SQL fino: lexer/parser de `PUT`/`GET`/`SELECT`/`WHERE`, `EXPLAIN` mínimo y REPL `michi shell` con resaltado (crate nuevo `michi-sql`, cierre de **Ciclo C**)
- Entrada de S11: S10 verde y los comandos de abajo funcionando

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- txn --verify --seed 42 --cases 200
```

```
seed=42 cases=200 si_violations=50 si_min_ce=2 ssi_violations=0 ssi_aborts=90 write_skew(SI=FAIL,SSI=PASS) fekete_ro(SI=FAIL,SSI=PASS)
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- txn --ssi --seed 42
```

```
seed=42 isolation=SSI txns=300 committed=306 ssi_aborts=256 write_skew_blocked=true ro_anomaly_blocked=true deadlock_detected=true as_of_ok=true gc_removed=4 gc_tombstones=1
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

```
cargo run --release -p michi-cli --bin michi -- verify --seed 42
```

Debe imprimir `accepted=100 violations=100 minimal=100`, los 4 mutantes `caught` y `status: OK`.

## Arquitectura actual

Workspace con 9 crates: `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits` (→ `michi-core`), `michi-verify` (→ `michi-core`, `michi-rng`), `michi-sim` (→ `michi-core`, `michi-rng`, `michi-traits`), `michi-storage` (→ `michi-rng`, `michi-wal`), `michi-txn` (→ `michi-rng`, `michi-wal`, `michi-verify`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos; solo dependencias `path` internas.

## Notas

- Hito `v0.1.0` etiquetado y verificado.
- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz` y la copia anterior se archiva como `michi-db-git-s<N>.tar.gz`.
- Pendiente: crear el repo remoto en GitHub (requiere `gh auth login`).
