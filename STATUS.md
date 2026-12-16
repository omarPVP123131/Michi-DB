# STATUS — Michi DB

- Último slice cerrado: **S36** — cierre de **Ciclo H (S33–S36)** y release **`v2.1.0`** (**RFC-0001..0024 Implemented**, tickets `MICHI-033..036` `Done` en `ISSUES.md`)
- Seed del último fallo: ninguno (**172 tests verdes**, **37/37** checks E2E en CI, 0 warnings, 0 crates externos)
- CI/CD GitHub Actions: `.github/workflows/ci.yml` (`passing`, 37 suites E2E + gate 0 dependencias) y `.github/workflows/release.yml` (`passing`, auto-release con binarios y `SHA256SUMS.txt`)

## Remotos y respaldos

- **GitHub**: `git@github.com:omarPVP123131/Michi-DB.git` (`main` + tags `v0.1.0`, `v1.0.0`, `v2.0.0`, `v2.0.1`, `v2.1.0` sincronizados por SSH).
- **Drive**: `/michi-db/michi-db-git.tar.gz` + snapshots históricos.
- **Autoría de commits**: `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>`.

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- serve --rel-selftest --seed 42
cargo run --release -p michi-cli --bin michi -- ha --seed 42
cargo run --release -p michi-cli --bin michi -- auth --seed 42
cargo run --release -p michi-cli --bin michi -- bench report --seed 42
```

## Arquitectura actual

Workspace con **16 crates** (licencia dual `MIT OR Apache-2.0`): `michi-core`, `michi-rng`, `michi-wal`, `michi-traits`, `michi-verify`, `michi-sim`, `michi-storage`, `michi-txn`, `michi-sql`, `michi-net`, `michi-raft`, `michi-shard`, `michi-codegen`, `michi-nostd` (`#![no_std]`, solo `core`), `michi-embed` (C-ABI `staticlib` + `include/michi.h`) y `michi-cli` (único binario `michi`). Grafo acíclico, cero crates externos.

## Notas

- **Regla 8 (RFC-first)**: RFC-0001..0024 (`Implemented`).
- **Drive siempre**: al cerrar cada slice se sube `.git` a `/michi-db/michi-db-git.tar.gz`.
