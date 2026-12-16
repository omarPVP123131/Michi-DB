# STATUS — Michi DB

- Último slice cerrado: **S22** (inicio de **Ciclo F** — **RFC-0010 Implemented**)
- Seed del último fallo: ninguno (142 tests verdes)
- Siguiente slice: **S23** — motor columnar HTAP, compresión Elias-Fano/LZ4-like/dictionary e índices invertido/R-tree/HNSW: **RFC-0011 propuesto** en `rfcs/0011-s23-columnar-htap-indexes.md`
- Entrada de S23: S22 verde + aprobación de `rfcs/0011-s23-columnar-htap-indexes.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s21`.
- **Autoría de commits**: `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- jit --seed 42 --exprs 100000
```

```
seed=42 exprs=100000 mismatches=0 deep_spills=9 deep_ok=true interp_us=... jit_us=... speedup=~12x wx_enforced=true
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- bench sql --seed 42
cargo run --release -p michi-cli --bin michi -- shell --pgwire-test
cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
cargo run --release -p michi-cli --bin michi -- raft --chaos --seed 42 --seeds 200
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
```

## Arquitectura actual

Workspace con **14 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal`, `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql`, `michi-net`, `michi-raft`, `michi-shard`, `michi-codegen` (→ `michi-rng`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001..0010 (`Implemented`), RFC-0011 (`Proposed` para S23).
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
