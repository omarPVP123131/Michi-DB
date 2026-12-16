# RFC-0020: Soak & Chaos Operativo Multi-Proceso y Cierre de Release `v2.0.0` (`michi-cli`) — S32

- **Estado**: Implemented
- **Slice**: S32 (cierre de **Ciclo G · S27–S32** y release **`v2.0.0`**)
- **Crate(s)**: `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Cerrar el **Ciclo G (S27–S32)** y etiquetar el release **`v2.0.0`** con una suite de **soak & chaos operativo multi-proceso (`michi soak --seed 42`)** que somete al servidor real `michi serve` (PostgreSQL v3 wire protocol + SSI + WAL durable + `ConnectionPool` + `PreparedStatement`) a tráfico concurrente de clientes TCP mientras el servidor sufre **reinicios en caliente / caídas abruptas (*rolling restarts*)**, verifica que **ninguna transacción confirmada se pierda ni se duplique** (0 pérdidas, 0 discrepancias contra un ledger de referencia y verificación de linealizabilidad en `michi_verify::check_kv`), ejecuta una **auditoría completa de los comandos del binario `michi`** y cierra la documentación de release (`CHANGELOG.md`, `README.md`, `STATUS.md`, `ROADMAP.md`, tag **`v2.0.0`** en GitHub y snapshot final en Google Drive).

## 2. Diseño detallado

- **Harness de Soak & Rolling-Restart (`michi soak --seed 42 --rounds 5 --workers 4`)**:
  - Mantiene un ledger de referencia en memoria (`expected: BTreeMap<String, String>`) con las escrituras **estrictamente confirmadas** (`COMMIT ok`) por los clientes TCP.
  - Ejecuta `R = 5` rondas de *rolling restart* sobre el mismo archivo WAL:
    1. Arranca un servidor real `michi serve` autenticado en puertos TCP/HTTP efímeros.
    2. Lanza `W = 4` workers concurrentes compartiendo un `ConnectionPool` (max 3 conexiones) que ejecutan transacciones `BEGIN; PUT ...; COMMIT` vía `PreparedStatement` + consultas `GET` y verificaciones periódicas contra `/health` y `/metrics`.
    3. Detiene abruptamente/reinicia el servidor al final de cada ronda.
    4. Tras el reinicio final, reconecta un cliente auditor y verifica contra el ledger que **100% de las escrituras confirmadas persisten exactamente** (`lost=0`, `corrupted=0`), que ningún valor *rolled-back* se filtró, y que la historia de lecturas/escrituras es linealizable (`linearizable=true`).
- **Auditoría y Release `v2.0.0`**:
  - Verifica `cargo test` (100% verde, 0 warnings), 0 crates externos (`grep -c '^source = ' Cargo.lock == 0`), actualización final de `CHANGELOG.md` con sección `[v2.0.0]` y creación/push del tag anotado **`v2.0.0`** bajo `omarPVP123131 <119919033+omarPVP123131@users.noreply.github.com>`.

## 3. Criterios de aceptación verificables

- `michi soak --seed 42 --rounds 5 --workers 4` pasa con `lost=0 corrupted=0 restarts=5 health_checks=5 linearizable=true status: OK`.
- Suite completa de 16 crates verde sin warnings y tag `v2.0.0` publicado en GitHub + respaldo en Drive.

## 4. Fuera de alcance

- Despliegue en nube multi-región real y auditoría criptográfica externa por terceros.
