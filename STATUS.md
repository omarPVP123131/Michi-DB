# STATUS — Michi DB

- Último slice cerrado: **S1**
- Seed del último fallo: ninguno (todos los tests verdes)
- Siguiente slice: **S2** — modelo KV de referencia + checker de linealizabilidad + contraejemplo mínimo (crate `michi-verify`)
- Entrada de S2: S1 verde y el comando de abajo funcionando

## Comando de demostración

```
cargo run --release -p michi-cli --bin michi -- sim --seed 42 --steps 10000 --nodes 3
```

Debe imprimir el mismo digest en cualquier máquina y en cualquier ejecución:

```
seed=42 steps=10000 nodes=3 digest=847f8211f0ad9cd7 dropped=552
```

## Arquitectura actual

Workspace con 5 crates: `michi-core`, `michi-rng`, `michi-traits`, `michi-sim`, `michi-cli` (único binario `michi`). Cero crates externos; solo dependencias `path` internas.

## Notas

- El binario todavía enlaza `libc` de forma dinámica. El estático sin libc es **S26**.
- CI externo permitido solo como oráculo, nunca enlazado.
- La historia de git se guarda también como copia del directorio `.git` en Drive, dentro de `/michi-db/`.
