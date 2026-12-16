# RFC-0022: Clúster HA — `michi serve` sobre Raft Cifrado de 3 Nodos con Failover de Líder (`michi-cli`, `michi-raft`) — S34

- **Estado**: Implemented
- **Ticket**: `MICHI-034`
- **Slice**: S34 (Ciclo H · Endurecimiento a producción)
- **Crate(s)**: `michi-sql`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Unificar el servidor Postgres v3 (`michi serve`) con un clúster replicado de **3 nodos con consenso Raft + WAL durable + transporte TCP cifrado ChaCha20-Poly1305**, de modo que las escrituras recibidas por clientes pgwire se repliquen por quórum mayoritario y, ante la muerte del líder actual, el clúster elija un nuevo líder automáticamente y los clientes completen escrituras/lecturas con **0 pérdidas y linealizabilidad garantizada**.

## 2. Criterios de aceptación verificables

- `michi ha --seed 42` levanta 3 nodos HA, recibe tráfico pgwire concurrente, mata al nodo líder en vuelo, elige nuevo líder automáticamente, continúa sirviendo tráfico pgwire y verifica `leader_failover=true lost=0 linearizable=true status: OK`.
