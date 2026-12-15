# Contribuir a Michi DB

Gracias por tu interés en contribuir a **Michi DB**. Este repositorio sigue reglas estrictas de ingeniería para mantenerse verificable, acíclico y libre de dependencias externas.

## Reglas no negociables

1. **Zero dependencies**: ningún crate en `crates/*` puede declarar dependencias de `crates.io` ni enlazar librerías externas (`OpenSSL`, `zlib`, `RocksDB`, etc.). Solo se permiten `core`, `std` y crates hermanos por `path`.
2. **Grafo de dependencias acíclico**: valida siempre `cargo tree` antes de abrir un PR. `michi-cli` es el único binario.
3. **Flujo RFC-first**: todo subsistema o cambio arquitectónico requiere un RFC en `rfcs/NNNN-titulo.md` basado en [`rfcs/0000-template.md`](rfcs/0000-template.md) antes de escribir código.
4. **Slices verticales y comandos demostrables**: cada cambio significativo debe dejar `cargo test` en verde, cero warnings de `rustc` y un comando de una línea que demuestre la nueva propiedad.
5. **Determinismo y oráculos**: cualquier simulación o prueba aleatoria debe usar `michi-rng::Pcg32` con semilla explícita para que toda falla sea 100% reproducible con `--seed N`.

## Cómo verificar tus cambios

```bash
# Suite completa de tests (0 warnings)
cargo test

# Compilación release y verificación rápida de no-regresión
cargo build --release
./target/release/michi verify --seed 42
./target/release/michi bench crash --seed 42 --kills 1000
./target/release/michi txn --verify --seed 42 --cases 100
./target/release/michi raft --chaos --seed 42 --seeds 50
./target/release/michi chaos --nodes 3 --seed 42
```

### Regenerar *golden files*

Si modificas deliberadamente un formato versionado o el generador de historias, regenera los *golden files* con el propio binario y revisa el diff byte a byte:

```bash
./target/release/michi verify --render --seed 42 > crates/michi-verify/golden/seed-42.history
./target/release/michi verify --report --seed 42 --cases 100 > crates/michi-verify/golden/seed-42.report
./target/release/michi wal --render > crates/michi-wal/golden/format-v1.txt
```

## Convención de commits

Usamos Conventional Commits con alcance de crate:

- `feat(raft): ...`
- `fix(storage): ...`
- `docs(rfc): ...`
- `test(verify): ...`

## Licencia de contribuciones

Salvo declaración explícita en contrario, toda contribución enviada se licencia dualmente bajo `MIT OR Apache-2.0` (ver `LICENSE-MIT` y `LICENSE-APACHE`).
