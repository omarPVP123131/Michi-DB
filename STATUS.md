# STATUS — Michi DB

- Último slice cerrado: **S26** — cierre de **Ciclo F** y del roadmap completo **S1–S26** (**RFC-0001..0014 Implemented**)
- Seed del último fallo: ninguno (**161 tests verdes**, 0 warnings, 0 crates externos)
- Siguiente fase: **Ciclo G · Lo inagotable** (EPaxos, geo-replicación libre de conflictos, índices aprendidos, almacenamiento desagregado, modo embebido, drivers wire protocol, spec pública de formato de disco y benchmarks externos)

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s25`.
- **Autoría de commits**: `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- nostd --seed 42
ldd /tmp/michi-nostd-build/michi-nostd-static
```

```
seed=42 ops=40 lib_replay_ok=true lib_linearizable=true static_elf_bytes=25312 ldd_not_dynamic=true elf_replay_ok=true elf_linearizable=true
status: OK
	not a dynamic executable
```

```
cargo run --release -p michi-cli --bin michi -- doctor --seed 42
cargo run --release -p michi-cli --bin michi -- ui --snapshot --seed 42
cargo run --release -p michi-cli --bin michi -- security --seed 42
cargo run --release -p michi-cli --bin michi -- htap --seed 42
cargo run --release -p michi-cli --bin michi -- jit --seed 42 --exprs 100000
cargo run --release -p michi-cli --bin michi -- bench sql --seed 42
cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
```

## Arquitectura actual

Workspace con **15 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal`, `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql`, `michi-net`, `michi-raft`, `michi-shard`, `michi-codegen`, `michi-nostd` (`#![no_std]`, solo `core`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001..0014 (`Implemented`).
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
