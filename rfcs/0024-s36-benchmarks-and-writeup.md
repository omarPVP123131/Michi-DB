# RFC-0024: Benchmarks Públicos Reproducibles y Write-Up Técnico (`michi-cli`, `docs/benchmarks.md`) — S36

- **Estado**: Implemented
- **Ticket**: `MICHI-036`
- **Slice**: S36 (cierre de **Ciclo H · Endurecimiento a producción**)
- **Crate(s)**: `michi-cli`, `docs/benchmarks.md`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Construir un comando unificado **`michi bench report --seed 42`** que ejecuta de forma reproducible todas las cargas de rendimiento reales del motor (WAL/LSM OLTP throughput & latencias `p50`/`p99`, JIT x86-64 vs intérprete, compresión columnar HTAP + HNSW, RMI vs búsqueda binaria, YCSB/TPC-C y pgwire `michi serve`) e imprime una tabla Markdown verificable, acompañada del documento técnico público **`docs/benchmarks.md`**.

## 2. Criterios de aceptación verificables

- `michi bench report --seed 42` imprime reporte completo con latencias/ratios reales y `status: OK`, `docs/benchmarks.md` publicado y CI de GitHub Actions actualizado cubriendo S33–S36 en verde.
