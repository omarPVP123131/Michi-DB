# RFC-0010: Codegen JIT x86-64 Propio para Expresiones (`michi-codegen`) — S22

- **Estado**: Implemented
- **Slice**: S22 (Inicio de **Ciclo F · Motores y verificación**)
- **Crate(s)**: `michi-codegen` (nuevo), `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Construir un **compilador JIT x86-64 desde cero** en el crate nuevo `michi-codegen` (cero dependencias externas, sin LLVM ni Cranelift) que traduce un IR de expresiones aritméticas y predicados (`ExprIr`: constantes `i64`, parámetros `arg0..arg3`, `+`, `-`, `*`, comparaciones `=`, `!=`, `<`, `<=`, `>`, `>=`, ramas condicionales `If`) a **código máquina x86-64 System V ABI** real (`REX.W`, `ModRM`, `mov`, `add`, `sub`, `imul`, `cmp`, `setcc`, `movzx`, `ret`), lo aloja en memoria ejecutable mediante syscall crudo `mmap(PROT_READ|PROT_WRITE)` → `mprotect(PROT_READ|PROT_EXEC)` (W^X estricto!) y lo verifica diferencialmente contra el intérprete en **100.000 expresiones aleatorias**.

## 2. Arquitectura y grafo de dependencias

```
michi-codegen  →  michi-rng
michi-cli      →  ... + michi-codegen
```

- **Instruction Selection + Register Allocation**: asignador lineal sobre registros volátiles System V (`rax`, `rcx`, `rdx`, `r8`, `r9`, `r10`, `r11`) con *spilling* limpio en stack cuando la profundidad de expresión supera los registros libres.
- **Emisor x86-64 (`x64.rs`)**: emite bytes de instrucciones reales con desensamblador/hex-dump integrado para depuración (`disasm_hex`).
- **Memoria ejecutable W^X (`mem.rs`)**: `mmap` RW → copiar código → `mprotect` RX (nunca RWX simultáneo!) → cast a `extern "C" fn(i64, i64, i64, i64) -> i64` → `munmap` en `Drop`.

## 3. Criterios de aceptación verificables

- Tests unitarios: emisión exacta de opcodes x86-64, *spilling* en expresiones profundas, W^X (`mmap`+`mprotect`+`munmap`) y **differential testing de 100.000 expresiones aleatorias** JIT == intérprete con 0 divergencias.
- **Comando de demostración**: `michi jit --seed 42 --exprs 100000` imprimiendo aceleración medida (JIT vs intérprete), 0 divergencias y `status: OK`.

## 4. Fuera de alcance

- Motor columnar HTAP + índices invertido/R-tree/HNSW (→ **S23**).
