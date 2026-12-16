# STATUS — Michi DB

- Último slice cerrado: **S25** (**Ciclo F** — **RFC-0013 Implemented**)
- Seed del último fallo: ninguno (159 tests verdes)
- Siguiente slice: **S26** — modo núcleo `#![no_std]`, allocator propio, syscalls crudos y binario estático sin `libc` (`ldd` → «not a dynamic executable»): **RFC-0014 propuesto** en `rfcs/0014-s26-nostd-kernel-mode-static-binary.md`
- Entrada de S26: S25 verde + aprobación de `rfcs/0014-s26-nostd-kernel-mode-static-binary.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s24`.
- **Autoría de commits**: `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- doctor --seed 42
cargo run --release -p michi-cli --bin michi -- ui --snapshot --seed 42
```

```
seed=42 raw_syscalls=true simd=true jit_ok=true props_ok=true mc_full=7614 mc_por=288 por_reduction=96.2% mc_mutant_caught=true fuzz_edges=13 bug_replayed=true replay_min_len=3
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- security --seed 42
cargo run --release -p michi-cli --bin michi -- htap --seed 42
cargo run --release -p michi-cli --bin michi -- jit --seed 42 --exprs 100000
cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
```

## Arquitectura actual

Workspace con **14 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal`, `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql`, `michi-net`, `michi-raft`, `michi-shard`, `michi-codegen` (→ `michi-rng`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001..0013 (`Implemented`), RFC-0014 (`Proposed` para S26).
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
