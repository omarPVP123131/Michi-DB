# RFC-0015: EPaxos — Consenso Sin Líder con Commit en 1 RTT (`michi-raft`) — S27

- **Estado**: Implemented
- **Slice**: S27 (inicio de **Ciclo G · Lo inagotable y camino a producción**)
- **Crate(s)**: `michi-raft`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Añadir a `michi-raft` (cero dependencias externas) una implementación determinista y verificada de **Egalitarian Paxos (EPaxos, Moraru et al. SOSP 2013)**: consenso **sin líder único** donde cualquier réplica puede proponer comandos y confirmarlos en **1 RTT** (*fast-path*) cuando no hay conflictos de clave concurrentes, cayendo automáticamente a un **2 RTT** (*slow-path* Paxos) cuando dos réplicas proponen comandos en conflicto simultáneamente, con **ejecución determinista mediante grafo de dependencias y componentes fuertemente conexas (algoritmo de Tarjan)** verificada contra el oráculo de linealizabilidad `michi_verify::check_kv` de S2.

## 2. Diseño detallado

- **Modelo de instancias (`crates/michi-raft/src/epaxos.rs`)**:
  - Clúster de `N = 5` réplicas (`F = 2`, *fast quorum* `F + floor((F+1)/2) = 3` respuestas además del coordinador = 4 de 5; *slow quorum* `F + 1 = 3` de 5).
  - Cada réplica `r` mantiene un espacio de instancias `(r, inst_id)` con estado `PreAccepted | Accepted | Committed | Executed`, comando (`Put(k, v)` / `Get(k)` / `NoOp`), número de secuencia `seq: u64` y conjunto de dependencias `deps: BTreeSet<InstanceId>` sobre comandos con la misma clave (*interference relation*).
- **Fases del protocolo**:
  1. **Fase 1 (`PreAccept` / `PreAcceptOk`)**: el coordinador elige `seq = 1 + max(seq de conflictos)` y `deps = {instancias que interfieren}` y difunde `PreAccept`. Cada réplica actualiza `(seq, deps)` con sus propios conflictos locales y responde `PreAcceptOk`.
  2. **Decisión Fast-Path vs Slow-Path**:
     - Si el coordinador recibe un *fast quorum* de respuestas **idénticas** a su `(seq, deps)` propuesto → **Commit directo en 1 RTT** (`fast_commits += 1`).
     - Si alguna respuesta difiere (conflicto concurrente detectado) → une `deps` y toma `max(seq)`, ejecuta **Fase 2 (`Accept` / `AcceptOk`)** con quórum de mayoría (`slow_commits += 1`) y luego difunde `Commit`.
  3. **Ejecución determinista por Tarjan SCC**:
     - Construye el subgrafo de dependencias transitivas desde la instancia objetivo, espera que todas estén `Committed`, calcula sus **componentes fuertemente conexas (SCC)** en orden topológico inverso con el algoritmo de **Tarjan**, ordena cada SCC por `(seq, replica_id, inst_id)` y aplica los comandos al registro KV exactamente en el mismo orden en TODAS las réplicas (rompiendo ciclos de dependencias de forma 100% determinista).
  4. **Explicit Prepare (recuperación ante caída de coordinador)**: si un coordinador falla a mitad de propuesta, otra réplica toma el relevo con ballot superior y completa o resuelve a `NoOp`.
- **Verificación**:
  - Simulación determinista multi-cliente sobre 5 réplicas con claves disjuntas (verifica >80% de *fast-path* 1-RTT), claves calientes concurrentes (verifica *slow-path* + ciclos de dependencias resueltos por Tarjan SCC), caída de coordinador (verifica *Explicit Prepare*), convergencia idéntica de estado en las 5 réplicas y **linealizabilidad 100% verificada por `michi_verify::check_kv`**.

## 3. Criterios de aceptación verificables

- Tests unitarios en `michi-raft::epaxos`: commit en 1 RTT sin conflictos, resolución de conflicto concurrente por *slow-path* + ciclos en Tarjan SCC, recuperación *Explicit Prepare* tras caída de coordinador, convergencia exacta de las 5 réplicas y veredicto `LINEARIZABLE` en `michi_verify::check_kv`.
- **Comando de demostración**: `michi epaxos --seed 42` con conteo de `fast_1rtt`, `slow_2rtt`, `scc_cycles`, `replicas_converged=true`, `linearizable=true` y `status: OK`.

## 4. Fuera de alcance

- Índices aprendidos RMI sobre SSTables (→ **S28**).
- Modo embebido C-ABI y especificación formal de formatos en disco (→ **S29**).
- Daemon unificado persistente `michi serve` para uso real por clientes externos (→ **S30**).
