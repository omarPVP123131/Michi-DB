# Documentación de Michi DB

Guía técnica completa sobre qué es **Michi DB**, cómo está organizado y cómo funciona cada subsistema desde los syscalls crudos hasta el clúster Raft cifrado.

## Orden de lectura recomendado

1. **[Arquitectura y filosofía (`architecture.md`)](architecture.md)** — Visión general, grafo de crates, por qué *zero dependencies*, abstracciones de I/O (`Clock`/`Network`/`Storage`/`Consensus`) y flujo de datos de punta a punta.
2. **[Almacenamiento, WAL y SSTables (`storage-and-wal.md`)](storage-and-wal.md)** — Formatos binarios en disco (`MCHI`, `MSST`, `MMAN`), CRC32C/xxHash64, SSE2 bitpacking, syscalls crudos `asm!`, *group commit*, SkipList en arena y *leveled compaction*.
3. **[Transacciones y MVCC (`transactions.md`)](transactions.md)** — TSO lock-free, MVCC, Snapshot Isolation vs Serializable Snapshot Isolation (SSI), *write skew*, anomalía *read-only* de Fekete, *wait-for graph* de deadlocks, `AS OF` y GC.
4. **[Consenso Raft y red propia (`consensus-and-network.md`)](consensus-and-network.md)** — Máquina de estados Raft, barrera *no-op* (§8), `ReadIndex`/leases, Joint Consensus, Learners/Witnesses, protocolo `MNET` v1, ChaCha20-Poly1305 RFC 8439, Gossip SWIM, Phi-Accrual y Merkle anti-entropy.
5. **[Verificación formal y caos (`verification-and-chaos.md`)](verification-and-chaos.md)** — Oráculos de linealizabilidad y serializabilidad, *mutation testing*, inyección de fallas en syscalls y *Deterministic Simulation Testing* (DST).
6. **[Referencia de CLI y SQL (`cli-reference.md`)](cli-reference.md)** — Todos los subcomandos del binario único `michi` y la gramática SQL de `michi shell`.
7. **[Especificación formal de formatos en disco y red (`disk-format-spec.md`)](disk-format-spec.md)** — Layout byte-a-byte de `MCHI`, `MSST`, `MMAN`, `MNET` y `MENC` con checksums y vectores golden.
8. **[Benchmarks públicos reproducibles (`benchmarks.md`)](benchmarks.md)** — Resultados verificados de LSM, JIT, HTAP, RMI, EPaxos, HA y soak.

## Documentos de gobierno

- **[`ROADMAP.md`](../ROADMAP.md)** — Plan completo por ciclos y slices (`S1`–`S36`).
- **[`ISSUES.md`](../ISSUES.md)** — Seguimiento de tickets de Ciclo H (`MICHI-033`–`MICHI-036`).
- **[`STATUS.md`](../STATUS.md)** — Estado actual (`v2.1.0`), comandos demostrables y remotos.
- **[`rfcs/`](../rfcs/0000-template.md)** — Especificaciones RFC por subsistema (`RFC-0001`–`RFC-0024`).
- **[`CONTRIBUTING.md`](../CONTRIBUTING.md)** · **[`CHANGELOG.md`](../CHANGELOG.md)** · **[`SECURITY.md`](../SECURITY.md)**
