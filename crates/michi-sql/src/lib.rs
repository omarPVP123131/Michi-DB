pub mod auth;
pub mod bench;
pub mod catalog;
pub mod disagg;
pub mod driver;
pub mod exec;
pub mod lexer;
pub mod opt;
pub mod parser;
pub mod pgwire;
pub mod plan;
pub mod rel;
pub mod server;
pub mod soak;
pub mod types;
pub mod vec_exec;

pub use auth::{
    authorize_sql, base64_decode, base64_encode, hmac_sha256, pbkdf2_hmac_sha256,
    scram_client_final, scram_client_first, scram_client_verify_server_final,
    scram_server_handle_first, scram_server_verify_final, selftest_auth, sha256,
    AuthSelftestReport, Role, ScramServerStep1, ScramUser, UserStore,
};
pub use bench::{
    csv_export, csv_import, run_tpcc, run_ycsb, selftest_sql_bench, SqlBenchReport, TpccReport,
    YcsbReport,
};
pub use catalog::{Catalog, CatalogError, ColumnDef, Migration, TableSchema};
pub use disagg::{start_page_server, ComputeNode, PageServerHandle};
pub use driver::{
    selftest_disagg, ConnectionPool, DisaggReport, PooledConn, PreparedStatement,
};
pub use exec::{selftest_sql, ExecOutput, Session, SqlError, SqlSelftestReport};
pub use lexer::{highlight_ansi, render_diagnostic, tokenize, LexError, Span, Token, TokenKind};
pub use opt::{AccessPath, CostOptimizer, EquiDepthHistogram, HyperLogLog, TableStats};
pub use parser::{parse_script, CmpOp, Column, Expr, Field, ParseError, Stmt};
pub use pgwire::{selftest_pgwire, serve_pgwire_session, PgQueryResult, PgWireClient};
pub use plan::{build_plan, Plan, TxnAction};
pub use rel::{
    is_relational_sql, selftest_full_sql, DurableRelDb, FullSqlSelftestReport, RelDb, RelError,
    RelResult,
};
pub use server::{
    http_get, selftest_serve, selftest_serve_relational, selftest_serve_scram_rbac, start_server,
    PgAuthClient, RelServeSelftestReport, ServeSelftestReport, ServerConfig, ServerHandle,
    ServerMetrics,
};
pub use soak::{selftest_soak, SoakReport};
pub use types::{Decimal, SqlType, SqlValue};
pub use vec_exec::{
    run_vectorized_filter_sum, ColumnBatch, ColumnVector, ExplainTrace, TraceNode,
};
