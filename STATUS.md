# STATUS — Michi DB

- Último slice cerrado: **S32** — cierre de **Ciclo G (S27–S32)** y release **`v2.0.0`** (**RFC-0001..0020 Implemented**)
- Seed del último fallo: ninguno (**169 tests verdes**, **33/33** checks E2E de CI, 0 warnings, 0 crates externos)
- CI/CD GitHub Actions: `.github/workflows/ci.yml` (matriz completa de 33 suites + `-D warnings` + gate 0 dependencias) y `.github/workflows/release.yml` (CI gate + auto-tag opcional + GitHub Release con binarios y `SHA256SUMS.txt`)

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0`, `v2.0.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots `s1`–`s31`.
- **Autoría de commits**: `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- soak --seed 42 --rounds 5 --workers 4
cargo run --release -p michi-cli --bin michi -- serve --selftest --seed 42
cargo run --release -p michi-cli --bin michi -- disagg --seed 42
cargo run --release -p michi-cli --bin michi -- embed --seed 42
cargo run --release -p michi-cli --bin michi -- nostd --seed 42
```

```
seed=42 rounds=5 workers=4 committed_txns=20 rolled_back=5 health_checks=5 lost=0 corrupted=0 rollback_leaks=0 linearizable=true
status: OK
```

## Arquitectura actual

Workspace con **16 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal`, `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql`, `michi-net`, `michi-raft`, `michi-shard`, `michi-codegen`, `michi-nostd` (`#![no_std]`, solo `core`), `michi-embed` (C-ABI `staticlib` + `include/michi.h`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001..0020 (`Implemented`).
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
