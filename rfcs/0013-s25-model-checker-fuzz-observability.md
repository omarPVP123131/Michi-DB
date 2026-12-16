# RFC-0013: Model Checker con POR, Spec TLA+-like, Fuzzer Propio, Replay de Bugs, `doctor`, `ui`, Métricas y Tracing (`michi-verify`, `michi-cli`) — S25

- **Estado**: Implemented
- **Slice**: S25 (Ciclo F · Motores y verificación)
- **Crate(s)**: `michi-verify`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Completar la plataforma de verificación formal, fuzzing y observabilidad de Michi DB (cero dependencias externas) en `michi-verify` y `michi-cli`: un **model checker de estados finitos con reducción de orden parcial (POR / ample sets)** ejecutando una **especificación TLA+-like** del protocolo de elecciones/replicación y del registro KV, un **fuzzer guiado por cobertura de ramas propia** con **minimización y replay determinista de bugs**, además de las herramientas operativas de diagnóstico y observabilidad: **`michi doctor`**, **`michi ui`** (tablero ANSI de estado, métricas y trazas), **histogramas HDR/contadores** y **tracing distribuido por spans** con propagación de `trace_id`/`span_id`.

## 2. Diseño detallado

- **Model Checker con POR y Spec TLA+-like (`model_check.rs`)**:
  - Trait `TlaSpec` (`State`, `Action`, `init()`, `actions(&State)`, `step(&State, Action)`, `invariants(&State)`, `independent(a, b)`).
  - Explorador BFS/DFS con detección de estados visitados y **Partial Order Reduction (POR)**: cuando un conjunto de acciones es independiente de las demás transiciones habilitadas (*ample set*), poda interleavings redundantes y reporta estados explorados sin POR vs con POR (`por_reduction_pct`), garantizando equivalencia de invariantes y devolviendo traza mínima ante cualquier violación (verificado con una spec mutada a propósito).
- **Fuzzer Guiado por Cobertura y Replay de Bugs (`fuzz.rs`)**:
  - `CoverageMap` de aristas propias + corpus evolutivo con mutadores deterministas (bit-flip, splice, insert, truncate, boundary values) sobre los parsers/codecs de Michi DB (framing binario, SQL, expresiones).
  - `BugReplayer`: serializa cualquier semilla/input que dispara un fallo a un artefacto reproducible + `shrink()` mínimo para replay en 1 línea.
- **Observabilidad, Tracing, `doctor` y `ui` (`observability.rs`, `michi-cli`)**:
  - `MetricsRegistry`: contadores, gauges e histogramas de percentiles (`p50`/`p95`/`p99`) sin dependencias externas.
  - `Tracer`: spans jerárquicos (`trace_id`, `span_id`, `parent_id`, duración, atributos) con renderizado tipo árbol/flame.
  - `michi doctor --seed 42`: diagnóstico integral de salud del entorno (syscalls crudos, SSE2, W^X JIT, integridad de golden files, invariantes del model checker y smoke del fuzzer).
  - `michi ui --snapshot`: vista TUI/ANSI compacta con métricas, percentiles, estado de subsistemas y árbol de trazas distribuidas.

## 3. Criterios de aceptación verificables

- Tests unitarios: model checker POR explora significativamente menos estados que exploración exhaustiva preservando el mismo veredicto de invariantes, detecta violación con contraejemplo mínimo en spec mutada, fuzzer descubre ramas nuevas y minimiza un bug sintético con replay determinista exacto, métricas (`p50`/`p95`/`p99`) y spans padre-hijo exactos.
- **Comandos de demostración**: `michi doctor --seed 42` y `michi ui --snapshot --seed 42` con `status: OK`.

## 4. Fuera de alcance

- Modo núcleo `#![no_std]`, allocator propio, syscalls crudos sin libc y binario estático (`ldd` → «not a dynamic executable») (→ **S26**).
