# STATUS — Michi DB

- Último slice cerrado: **S2**
- Seed del último fallo: ninguno (28 tests verdes)
- Siguiente slice: **S3** — property runner propio, `michi verify --seed N`, golden de historias y mutation test del checker
- Entrada de S3: S2 verde y los dos comandos de abajo funcionando

## Comandos de demostración

```
cargo run --release -p michi-cli --bin michi -- sim --seed 42 --steps 10000 --nodes 3
```

Debe imprimir el mismo digest en cualquier máquina y en cualquier ejecución:

```
seed=42 steps=10000 nodes=3 digest=847f8211f0ad9cd7 dropped=552
```

```
cargo run --release -p michi-cli --bin michi -- verify
```

Debe imprimir `verdict: VIOLATION` con un contraejemplo mínimo de 2 eventos, y `control: Linearizable { order: [1, 2] }`.

## Arquitectura actual

Workspace con 6 crates: `michi-core`, `michi-rng`, `michi-traits`, `michi-sim`, `michi-verify`, `michi-cli` (único binario `michi`). Cero crates externos; solo dependencias `path` internas.

## Notas

- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- La historia de git se guarda también como copia del directorio `.git` en Drive, dentro de `/michi-db/`.
- Pendiente: crear el repo remoto en GitHub (requiere `gh auth login`).
