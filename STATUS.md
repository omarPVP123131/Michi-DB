# STATUS — Michi DB

- Último slice cerrado: **S24** (**Ciclo F** — **RFC-0012 Implemented**)
- Seed del último fallo: ninguno (154 tests verdes)
- Siguiente slice: **S25** — model checker con reducción de orden parcial (POR), spec TLA+-like, fuzzer propio, replay de bugs, `doctor`, `ui`, métricas y tracing: **RFC-0013 propuesto** en `rfcs/0013-s25-model-checker-fuzz-observability.md`
- Entrada de S25: S24 verde + aprobación de `rfcs/0013-s25-model-checker-fuzz-observability.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s23`.
- **Autoría de commits**: `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- security --seed 42
```

```
seed=42 sha256_nist=true key_id=2 rekeyed=31 snaps=3 chunks=32 dedup_ratio=2.61x pitr=5/5 scrub_checked=32 bitrot_detected=3/3 chain_len=10 head=8b29835a86c382a2 tamper_detected=3/3
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- htap --seed 42
cargo run --release -p michi-cli --bin michi -- jit --seed 42 --exprs 100000
cargo run --release -p michi-cli --bin michi -- bench sql --seed 42
cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
```

## Arquitectura actual

Workspace con **14 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal`, `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql`, `michi-net`, `michi-raft`, `michi-shard`, `michi-codegen` (→ `michi-rng`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001..0012 (`Implemented`), RFC-0013 (`Proposed` para S25).
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
