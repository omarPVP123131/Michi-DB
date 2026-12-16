# STATUS — Michi DB

- Último slice cerrado: **S23** (**Ciclo F** — **RFC-0011 Implemented**)
- Seed del último fallo: ninguno (149 tests verdes)
- Siguiente slice: **S24** — cifrado en reposo, deduplicación, snapshots incrementales, PITR, scrub continuo y cadenas tamper-evident: **RFC-0012 propuesto** en `rfcs/0012-s24-security-backup-pitr-scrub.md`
- Entrada de S24: S23 verde + aprobación de `rfcs/0012-s24-security-backup-pitr-scrub.md`

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s22`.
- **Autoría de commits**: `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- htap --seed 42
```

```
seed=42 rows=1020 sync_v=2 ef_ratio=2.80x dict_ratio=99.26x lz_ratio=19.70x projection=2/4 htap_agg_matches=true bm25_top=30 rtree_pts=500 rtree_mismatches=0 hnsw_vecs=300 hnsw_recall5=1.000
status: OK
```

```
cargo run --release -p michi-cli --bin michi -- jit --seed 42 --exprs 100000
cargo run --release -p michi-cli --bin michi -- bench sql --seed 42
cargo run --release -p michi-cli --bin michi -- shell --pgwire-test
cargo run --release -p michi-cli --bin michi -- chaos --nodes 3 --seed 42
cargo run --release -p michi-cli --bin michi -- bench crash --seed 42
```

## Arquitectura actual

Workspace con **14 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal`, `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql`, `michi-net`, `michi-raft`, `michi-shard`, `michi-codegen` (→ `michi-rng`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001..0011 (`Implemented`), RFC-0012 (`Proposed` para S24).
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
