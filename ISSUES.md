# Tickets — Ciclo H (Endurecimiento a Producción · S33–S36)

> Nota: todos los tickets fueron especificados con RFC propio (`RFC-0021..0024`), implementados, verificados localmente y cubiertos en `.github/workflows/ci.yml`. Si querés espejarlos como GitHub Issues, autenticá `gh auth login`.

| Ticket | Slice | RFC | Estado | Título | Evidencia verificada |
|---|---|---|---|---|---|
| **MICHI-033** | S33 | [RFC-0021](rfcs/0021-s33-persistent-relational-serve.md) | `Done` | SQL relacional persistente (`CREATE TABLE`/`INSERT`/`UPDATE`/`JOIN`/`GROUP BY`) en `michi serve` sobre WAL durable | `michi serve --rel-selftest --seed 42` → `tables=2 join_rows=2 cdmx_rev=20.25 gdl_rev=50.05 persisted_after_restart=true` |
| **MICHI-034** | S34 | [RFC-0022](rfcs/0022-s34-ha-raft-serve.md) | `Done` | Clúster HA: `michi serve` sobre clúster Raft cifrado de 3 nodos TCP con failover automático de líder bajo tráfico pgwire | `michi ha --seed 42` → `old_leader=3 new_leader=1 leader_failover=true encrypted_frames=82 lost=0 linearizable=true` |
| **MICHI-035** | S35 | [RFC-0023](rfcs/0023-s35-scram-sha256-rbac.md) | `Done` | Seguridad real en `michi serve`: autenticación **SCRAM-SHA-256** (RFC 5802), usuarios/roles **RBAC** (`Admin`/`Writer`/`Reader`) | `michi auth --seed 42` → `rfc_vectors=true scram_mutual_ok=true bad_pw_rejected=true rbac_enforced=true tcp_scram_rbac_ok=true` |
| **MICHI-036** | S36 | [RFC-0024](rfcs/0024-s36-benchmarks-and-writeup.md) | `Done` | Benchmarks públicos reproducibles + write-up técnico en `docs/benchmarks.md` + CI completo S1–S36 | `michi bench report --seed 42` (`116k ops/s LSM`, `11.3x JIT`, `4.34x RMI`, `0 lost`) + `docs/benchmarks.md` |
