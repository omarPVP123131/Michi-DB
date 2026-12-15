# STATUS — Michi DB

- Último slice cerrado: **S5**
- Seed del último fallo: ninguno (72 tests verdes)
- Siguiente slice: **S6** — SSTables por bloques, bloom filters, índice sparse, flush, merge de niveles y compaction (crate `michi-storage`)
- Entrada de S6: S5 verde y los comandos de abajo funcionando

## Comandos de demostración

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

```
cargo run --release -p michi-cli --bin michi -- verify --demo
```

Debe imprimir `verdict: VIOLATION` con un contraejemplo mínimo de 2 eventos y `control: Linearizable { order: [1, 2] }`.

Golden (regenerables con el propio binario):

```
cargo run --release -p michi-cli --bin michi -- verify --render --seed 42
cargo run --release -p michi-cli --bin michi -- verify --report --seed 42 --cases 100
cargo run --release -p michi-cli --bin michi -- wal --render
```

## Arquitectura actual

Workspace con 8 crates: `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits` (→ `michi-core`), `michi-verify` (→ `michi-core`, `michi-rng`), `michi-sim` (→ `michi-core`, `michi-rng`, `michi-traits`), `michi-storage` (→ `michi-rng`, `michi-wal`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos; solo dependencias `path` internas.

## Notas

- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz` y la copia anterior se archiva como `michi-db-git-s<N>.tar.gz`.
- Pendiente: crear el repo remoto en GitHub (requiere `gh auth login`).
