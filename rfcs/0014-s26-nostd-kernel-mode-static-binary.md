# RFC-0014: Modo Núcleo `#![no_std]`, Allocator Propio, Syscalls Crudos y Binario Estático sin libc (`michi-nostd`) — S26

- **Estado**: Implemented
- **Slice**: S26 (cierre de **Ciclo F · Motores y verificación**)
- **Crate(s)**: `michi-nostd` (nuevo), `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Cerrar el roadmap S1–S26 construyendo el crate **`michi-nostd`**: una biblioteca `#![no_std]` (solo `core` + `alloc` sobre nuestro propio allocator) y un **binario estático x86-64 Linux `#![no_std]` / `#![no_main]` sin `libc`** enlazado directamente contra el kernel Linux (`-nostdlib -static`, punto de entrada `_start` en ensamblador, syscalls crudos `mmap`/`munmap`/`openat`/`read`/`write`/`fsync`/`close`/`exit_group`), que ejecuta el mismo motor KV `put`/`get` durable y se verifica de extremo a extremo contra **el mismo checker de linealizabilidad de S2 (`michi-verify`)**.

## 2. Diseño detallado

- **Biblioteca `#![no_std]` (`crates/michi-nostd/src/`)**:
  - `sys.rs`: wrappers `unsafe` sobre la instrucción `syscall` x86-64 (`SYS_READ=0`, `SYS_WRITE=1`, `SYS_CLOSE=3`, `SYS_MMAP=9`, `SYS_MUNMAP=11`, `SYS_FSYNC=74`, `SYS_OPENAT=257`, `SYS_EXIT_GROUP=231`), cero `libc`.
  - `alloc.rs`: allocator propio `MmapBumpAllocator` (implementando `core::alloc::GlobalAlloc`) respaldado por arenas pedidas al kernel con `mmap(MAP_PRIVATE | MAP_ANONYMOUS)` + free-list por clases de tamaño para reutilización de bloques sin fuga en operaciones repetidas.
  - `kv.rs`: motor KV `#![no_std]` (`NoStdKv`) con operaciones `put`/`get`, log durable por syscalls crudos y emisión de traza de historia (`INVOKE`/`RETURN`) verificable por el oráculo `michi_verify::check_kv` de S2.
- **Binario estático sin libc (`crates/michi-nostd/src/bin_static.rs`)**:
  - `#![no_std]`, `#![no_main]`, `#[global_allocator]`, `#[panic_handler]`, punto de entrada `_start` + `memcpy`/`memset`/`memmove`/`memcmp` propios en `core` para compilación directa con `rustc --crate-type bin -C relocation-model=static -C panic=abort -C link-arg=-nostdlib -C link-arg=-static`.
  - Al ejecutarse, corre un escenario KV durable por syscalls crudos e imprime la historia de operaciones en stdout; `ldd` sobre el ELF generado reporta exactamente **`not a dynamic executable`**.
- **Verificación integrada en `michi-cli` (`michi nostd --seed 42`)**:
  - Verifica `NoStdKv` (biblioteca `#![no_std]`) alimentando su historia de operaciones directamente al checker de linealizabilidad `michi_verify::check_kv` de S2, compila el binario estático sin `libc`, comprueba `ldd` → `not a dynamic executable` y ejecuta el binario estático verificando también la linealizabilidad de la historia emitida por el ELF sin `libc`.

## 3. Criterios de aceptación verificables

- Tests unitarios en `michi-nostd` (allocator propio, `NoStdKv` sin `std`) y en el workspace completo.
- Compilación del binario estático x86-64 sin `libc` verificada con `ldd` → **`not a dynamic executable`**.
- Historia emitida por el binario estático verificada `LINEARIZABLE` por el mismo `michi_verify::check_kv` de S2.
- **Comando de demostración**: `michi nostd --seed 42` con `static_elf=true ldd_not_dynamic=true linearizable=true status: OK`.

## 4. Fuera de alcance

- Ciclo G (EPaxos, índices aprendidos, almacenamiento desagregado, benchmarks externos y write-up público).
