# RFC-0023: Autenticación SCRAM-SHA-256 (RFC 5802) y Control de Acceso RBAC en `michi serve` (`michi-sql`) — S35

- **Estado**: Implemented
- **Ticket**: `MICHI-035`
- **Slice**: S35 (Ciclo H · Endurecimiento a producción)
- **Crate(s)**: `michi-sql`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Implementar desde cero (cero dependencias externas) las primitivas **HMAC-SHA-256 (RFC 2104)**, **PBKDF2-HMAC-SHA-256 (RFC 2898)** y el mecanismo de autenticación **SCRAM-SHA-256 (RFC 5802 / RFC 7677)** integrado en el handshake Postgres v3 de `michi serve`, junto con un sistema **RBAC** de usuarios y roles (`Admin`, `Writer`, `Reader`) que aplica permisos estrictos sobre DDL, DML y lecturas por conexión.

## 2. Criterios de aceptación verificables

- Vectores oficiales HMAC-SHA-256 / PBKDF2 / SCRAM-SHA-256 verdes, prueba mutua cliente-servidor (con verificación de `ServerSignature`), rechazo de credenciales inválidas y aplicación estricta de RBAC (`Reader` bloqueado en `PUT`/`INSERT`/`CREATE`, `Writer` bloqueado en `DROP`/`CREATE`, `Admin` permitido en todo).
- **Comando de demostración**: `michi auth --seed 42` con `rfc_vectors=true scram_mutual_ok=true bad_pw_rejected=true rbac_enforced=true status: OK`.
