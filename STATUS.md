# STATUS — Michi DB

- Último slice cerrado: **S21** (**Ciclo E completo — RFC-0009 Implemented**)
- Seed del último fallo: ninguno (141 tests verdes)
- Siguiente slice: **S22** — codegen JIT x86-64 propio (**inicio de Ciclo F**): **RFC-0010 propuesto** en `rfcs/0010-s22-x86-64-jit-codegen.md`
- Entrada de S22: S21 verde + aprobación de `rfcs/0010-s22-x86-64-jit-codegen.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s20`.
- **Autoría de commits**: `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>` (toda la historia unificada).

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- bench sql --seed 42
cargo run --release -p michi-cli --bin michi -- shell --pgwire-test
```

Deben imprimir `EXPLAIN (ANALYZE, TRACE)`, `opt_ok=true vec_ok=true pgwire_ok=true csv_ok=true tpcc_ok=true` y `pgwire_v3=ok ... status: OK`.

```
cargo run --release -p michi-cli --bin michi -- shell --sql-full
cargo run --release -p michi-cli --bin michi -- shard --geo --seed 42
cargo run --release -p michi-cli --bin michi -- shard --txns --seed 42
cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
cargo run --release -p michi-cli --bin michi -- raft --chaos --seed 42 --seeds 200
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
```

## Arquitectura actual

Workspace con **13 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal` (sin dependencias), `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql` (→ `michi-txn`, `michi-rng`, `michi-wal`), `michi-net`, `michi-raft`, `michi-shard` y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Ciclos A, B (`v0.1.0`), C, D (`v1.0.0`) y E cerrados.** Próximo: **Ciclo F** (JIT x86-64, columnar HTAP, criptografía en reposo, model checker y `#![no_std]`).
- **Regla 8 (RFC-first)**: RFC-0001..0009 (`Implemented`), RFC-0010 (`Proposed` para S22).
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
