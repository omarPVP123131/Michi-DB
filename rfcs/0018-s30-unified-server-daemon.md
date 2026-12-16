# RFC-0018: Servidor Unificado Persistente (`michi serve`) sobre Postgres v3 Wire Protocol + HTTP `/health` y `/metrics` — S30

- **Estado**: Implemented
- **Slice**: S30 (Ciclo G · Camino a producción)
- **Crate(s)**: `michi-sql`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Construir el daemon unificado **`michi serve`** (cero dependencias externas) que conecta de punta a punta a clientes externos reales por TCP con el motor durable de **Michi DB**:

1. **Listener Postgres v3 wire protocol (`--listen 127.0.0.1:5432`)** multi-cliente concurrente (un hilo por conexión sobre `Arc<Mutex<DurableEngine>>`) con autenticación opcional por token/password (mensaje `AuthenticationCleartextPassword` / `PasswordMessage`), transacciones reales `BEGIN` / `COMMIT` / `ROLLBACK` sobre MVCC+SSI, y persistencia durable en WAL/disco (sobreviviendo reinicios del servidor).
2. **Listener HTTP de observabilidad (`--http 127.0.0.1:9090`)** con endpoints estándar `GET /health` (`200 OK`, JSON con estado y uptime) y `GET /metrics` (formato texto compatible con Prometheus: `michi_queries_total`, `michi_connections_total`, `michi_txns_committed_total`, `michi_errors_total`).
3. **Verificación automatizada end-to-end (`michi serve --selftest`)**: levanta ambos listeners en puertos efímeros reales (`127.0.0.1:0`), abre múltiples clientes TCP concurrentes hablando Postgres v3 wire protocol (incluyendo `BEGIN`/`COMMIT`/`ROLLBACK` y consultas SQL), consulta `/health` y `/metrics` por HTTP crudo, **reinicia el servidor desde cero sobre el mismo WAL** y comprueba que todos los datos confirmados persisten exactamente.

## 2. Diseño detallado

- **Servidor unificado (`crates/michi-sql/src/server.rs`)**:
  - `ServerConfig { pg_addr, http_addr, db_path, password: Option<String>, max_connections }`.
  - `ServerHandle` con apagado limpio (`shutdown()` vía `AtomicBool`) y puertos enlazados reales (`pg_port()`, `http_port()`).
  - Protocolo Postgres v3: `StartupMessage`, handshake de autenticación opcional, `SimpleQuery ('Q')` con `RowDescription` + `DataRow` + `CommandComplete` + `ReadyForQuery` con estado transaccional real (`'I'` Idle / `'T'` InTx / `'E'` Failed), `Terminate ('X')`.
  - Endpoints HTTP/1.1 sin librerías externas: `/health` y `/metrics` en formato Prometheus exposition.
- **Integración CLI (`michi serve`)**:
  - Modo daemon real: `michi serve --db /path/to/michi.wal --listen 127.0.0.1:5432 --http 127.0.0.1:9090 [--password <secret>]`.
  - Modo verificación en 1 línea: `michi serve --selftest --seed 42`.

## 3. Criterios de aceptación verificables

- Tests unitarios y de integración en `michi-sql::server`: múltiples clientes pgwire concurrentes, autenticación válida e inválida, `BEGIN`/`COMMIT`/`ROLLBACK`, persistencia tras apagado y reinicio del daemon, y validación de `/health` + `/metrics`.
- **Comando de demostración**: `michi serve --selftest --seed 42` con `clients=4 queries=... auth_rejected=true persisted_after_restart=true health_200=true metrics_ok=true status: OK`.

## 4. Fuera de alcance

- Almacenamiento desagregado compute/page-server y driver cliente con *pooling* (→ **S31**).
- Soak & chaos multi-proceso y release `v2.0.0` (→ **S32**).
