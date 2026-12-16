use std::collections::BTreeMap;

use michi_wal::{ReplayMode, Wal, WalOp};

use crate::catalog::{Catalog, CatalogError, ColumnDef, Migration, TableSchema};
use crate::lexer::{render_diagnostic, Span};
use crate::types::{Decimal, SqlType, SqlValue};

pub type UdfFn = Box<dyn Fn(&[SqlValue]) -> Result<SqlValue, RelError> + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelError {
    Syntax { message: String, span: Span },
    Bind { message: String, span: Span },
    Catalog(CatalogError),
    Runtime(String),
}

impl RelError {
    pub fn render(&self, source: &str) -> String {
        match self {
            RelError::Syntax { message, span } | RelError::Bind { message, span } => {
                render_diagnostic(source, *span, message)
            }
            RelError::Catalog(e) => format!("catalog error: {:?}", e),
            RelError::Runtime(m) => format!("runtime error: {}", m),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelResult {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<SqlValue>>,
    pub message: Option<String>,
}

impl RelResult {
    pub fn ok(msg: impl Into<String>) -> Self {
        Self {
            headers: Vec::new(),
            rows: Vec::new(),
            message: Some(msg.into()),
        }
    }

    pub fn render(&self) -> String {
        if let Some(ref m) = self.message {
            return m.clone();
        }
        let mut widths: Vec<usize> = self.headers.iter().map(|h| h.len()).collect();
        let str_rows: Vec<Vec<String>> = self
            .rows
            .iter()
            .map(|r| r.iter().map(|v| v.display()).collect())
            .collect();
        for row in &str_rows {
            for (i, cell) in row.iter().enumerate() {
                if i < widths.len() && cell.len() > widths[i] {
                    widths[i] = cell.len();
                }
            }
        }
        let sep: Vec<String> = widths.iter().map(|&w| "-".repeat(w + 2)).collect();
        let border = format!("+{}+\n", sep.join("+"));
        let mut out = String::new();
        out.push_str(&border);
        out.push('|');
        for (i, h) in self.headers.iter().enumerate() {
            out.push_str(&format!(" {:w$} |", h, w = widths[i]));
        }
        out.push('\n');
        out.push_str(&border);
        for row in &str_rows {
            out.push('|');
            for (i, cell) in row.iter().enumerate() {
                out.push_str(&format!(" {:w$} |", cell, w = widths[i]));
            }
            out.push('\n');
        }
        out.push_str(&border);
        out.push_str(&format!("({} rows)", str_rows.len()));
        out
    }
}

#[derive(Clone, Debug)]
struct TableData {
    rows: Vec<Vec<SqlValue>>,
}

#[derive(Clone, Debug)]
enum RelTok {
    Word(String, Span),
    Str(String, Span),
    Num(String, Span),
    Sym(String, Span),
    Eof(Span),
}

impl RelTok {
    fn span(&self) -> Span {
        match self {
            RelTok::Word(_, s) | RelTok::Str(_, s) | RelTok::Num(_, s) | RelTok::Sym(_, s) | RelTok::Eof(s) => *s,
        }
    }
}

fn lex_rel(input: &str) -> Result<Vec<RelTok>, RelError> {
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut out = Vec::new();
    while pos < bytes.len() {
        let b = bytes[pos];
        if b.is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        let start = pos;
        match b {
            b'\'' => {
                pos += 1;
                let mut s = String::new();
                while pos < bytes.len() && bytes[pos] != b'\'' {
                    let ch = input[pos..].chars().next().unwrap();
                    s.push(ch);
                    pos += ch.len_utf8();
                }
                if pos >= bytes.len() {
                    return Err(RelError::Syntax {
                        message: "unterminated string".to_string(),
                        span: Span::new(start, pos),
                    });
                }
                pos += 1;
                out.push(RelTok::Str(s, Span::new(start, pos)));
            }
            b'0'..=b'9' => {
                while pos < bytes.len() && (bytes[pos].is_ascii_digit() || bytes[pos] == b'.') {
                    pos += 1;
                }
                out.push(RelTok::Num(input[start..pos].to_string(), Span::new(start, pos)));
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
                {
                    pos += 1;
                }
                out.push(RelTok::Word(input[start..pos].to_string(), Span::new(start, pos)));
            }
            b'!' | b'<' | b'>' if pos + 1 < bytes.len() && bytes[pos + 1] == b'=' => {
                pos += 2;
                out.push(RelTok::Sym(input[start..pos].to_string(), Span::new(start, pos)));
            }
            b',' | b';' | b'(' | b')' | b'*' | b'+' | b'-' | b'/' | b'=' | b'<' | b'>' | b'.' => {
                pos += 1;
                out.push(RelTok::Sym(input[start..pos].to_string(), Span::new(start, pos)));
            }
            _ => {
                return Err(RelError::Syntax {
                    message: format!("unexpected char '{}'", b as char),
                    span: Span::new(start, start + 1),
                });
            }
        }
    }
    out.push(RelTok::Eof(Span::new(pos, pos)));
    Ok(out)
}

#[derive(Clone, Debug)]
enum RExpr {
    Literal(SqlValue, Span),
    Col { table: Option<String>, name: String, span: Span },
    BinOp { left: Box<RExpr>, op: String, right: Box<RExpr> },
    Call { name: String, args: Vec<RExpr>, span: Span },
    Window {
        func: String,
        arg: Option<Box<RExpr>>,
        partition_by: Option<String>,
        order_by: Option<(String, bool)>,
    },
}

#[derive(Clone, Debug)]
struct SelectItem {
    expr: RExpr,
    alias: Option<String>,
}

#[derive(Clone, Debug)]
struct JoinClause {
    left_join: bool,
    table: String,
    left_col: (Option<String>, String),
    right_col: (Option<String>, String),
}

#[derive(Clone, Debug)]
struct SelectQuery {
    ctes: Vec<(String, SelectQuery)>,
    items: Vec<SelectItem>,
    from_table: String,
    joins: Vec<JoinClause>,
    filter: Option<RExpr>,
    group_by: Vec<String>,
    order_by: Option<(String, bool)>,
    limit: Option<usize>,
}

#[derive(Clone, Debug)]
enum RelStmt {
    CreateTable(TableSchema),
    DropTable(String),
    Insert {
        table: String,
        rows: Vec<Vec<(SqlValue, Span)>>,
    },
    Update {
        table: String,
        col: String,
        val: (SqlValue, Span),
        filter: Option<RExpr>,
    },
    Delete {
        table: String,
        filter: Option<RExpr>,
    },
    Select(SelectQuery),
}

struct RelParser {
    toks: Vec<RelTok>,
    pos: usize,
}

impl RelParser {
    fn new(toks: Vec<RelTok>) -> Self {
        Self { toks, pos: 0 }
    }

    fn peek(&self) -> &RelTok {
        &self.toks[self.pos.min(self.toks.len() - 1)]
    }

    fn next(&mut self) -> RelTok {
        let t = self.peek().clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn is_kw(&self, kw: &str) -> bool {
        match self.peek() {
            RelTok::Word(w, _) => w.eq_ignore_ascii_case(kw),
            _ => false,
        }
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        if self.is_kw(kw) {
            self.next();
            true
        } else {
            false
        }
    }

    fn eat_sym(&mut self, s: &str) -> bool {
        match self.peek() {
            RelTok::Sym(v, _) if v == s => {
                self.next();
                true
            }
            _ => false,
        }
    }

    fn expect_sym(&mut self, s: &str) -> Result<(), RelError> {
        if self.eat_sym(s) {
            Ok(())
        } else {
            Err(RelError::Syntax {
                message: format!("expected '{}'", s),
                span: self.peek().span(),
            })
        }
    }

    fn expect_kw(&mut self, kw: &str) -> Result<(), RelError> {
        if self.eat_kw(kw) {
            Ok(())
        } else {
            Err(RelError::Syntax {
                message: format!("expected '{}'", kw),
                span: self.peek().span(),
            })
        }
    }

    fn expect_ident(&mut self) -> Result<(String, Span), RelError> {
        match self.next() {
            RelTok::Word(w, s) => Ok((w, s)),
            other => Err(RelError::Syntax {
                message: "expected identifier".to_string(),
                span: other.span(),
            }),
        }
    }

    fn parse_literal(&mut self) -> Result<(SqlValue, Span), RelError> {
        let neg = self.eat_sym("-");
        match self.next() {
            RelTok::Str(s, sp) => Ok((SqlValue::Text(s), sp)),
            RelTok::Num(n, sp) => {
                let raw = if neg { format!("-{}", n) } else { n };
                if raw.contains('.') {
                    let d = Decimal::parse(&raw).ok_or(RelError::Syntax {
                        message: "invalid decimal literal".to_string(),
                        span: sp,
                    })?;
                    Ok((SqlValue::Decimal(d), sp))
                } else {
                    let i = raw.parse::<i64>().map_err(|_| RelError::Syntax {
                        message: "invalid int literal".to_string(),
                        span: sp,
                    })?;
                    Ok((SqlValue::Int(i), sp))
                }
            }
            RelTok::Word(w, sp) if w.eq_ignore_ascii_case("TRUE") => Ok((SqlValue::Bool(true), sp)),
            RelTok::Word(w, sp) if w.eq_ignore_ascii_case("FALSE") => {
                Ok((SqlValue::Bool(false), sp))
            }
            RelTok::Word(w, sp) if w.eq_ignore_ascii_case("NULL") => Ok((SqlValue::Null, sp)),
            other => Err(RelError::Syntax {
                message: "expected literal value".to_string(),
                span: other.span(),
            }),
        }
    }

    fn parse_type(&mut self) -> Result<SqlType, RelError> {
        let (w, sp) = self.expect_ident()?;
        match w.to_ascii_uppercase().as_str() {
            "INT" | "INTEGER" | "BIGINT" => Ok(SqlType::Int),
            "TEXT" | "VARCHAR" => Ok(SqlType::Text),
            "BOOL" | "BOOLEAN" => Ok(SqlType::Bool),
            "DECIMAL" | "NUMERIC" => {
                let mut scale = 2u8;
                if self.eat_sym("(") {
                    let _ = self.parse_literal()?;
                    if self.eat_sym(",") {
                        if let (SqlValue::Int(s), _) = self.parse_literal()? {
                            scale = s.clamp(0, 12) as u8;
                        }
                    }
                    self.expect_sym(")")?;
                }
                Ok(SqlType::Decimal(scale))
            }
            _ => Err(RelError::Syntax {
                message: format!("unknown SQL type '{}'", w),
                span: sp,
            }),
        }
    }

    fn parse_stmt(&mut self) -> Result<RelStmt, RelError> {
        if self.eat_kw("CREATE") {
            self.expect_kw("TABLE")?;
            let (name, _) = self.expect_ident()?;
            self.expect_sym("(")?;
            let mut columns = Vec::new();
            let mut pk = None;
            loop {
                let (cname, _) = self.expect_ident()?;
                let ty = self.parse_type()?;
                if self.eat_kw("PRIMARY") {
                    self.expect_kw("KEY")?;
                    pk = Some(columns.len());
                }
                columns.push(ColumnDef {
                    name: cname,
                    ty,
                    nullable: pk != Some(columns.len()),
                });
                if !self.eat_sym(",") {
                    break;
                }
            }
            self.expect_sym(")")?;
            return Ok(RelStmt::CreateTable(TableSchema {
                name,
                columns,
                primary_key: pk,
            }));
        }
        if self.eat_kw("DROP") {
            self.expect_kw("TABLE")?;
            let (name, _) = self.expect_ident()?;
            return Ok(RelStmt::DropTable(name));
        }
        if self.eat_kw("INSERT") {
            self.expect_kw("INTO")?;
            let (table, _) = self.expect_ident()?;
            self.expect_kw("VALUES")?;
            let mut rows = Vec::new();
            loop {
                self.expect_sym("(")?;
                let mut vals = Vec::new();
                loop {
                    vals.push(self.parse_literal()?);
                    if !self.eat_sym(",") {
                        break;
                    }
                }
                self.expect_sym(")")?;
                rows.push(vals);
                if !self.eat_sym(",") {
                    break;
                }
            }
            return Ok(RelStmt::Insert { table, rows });
        }
        if self.eat_kw("UPDATE") {
            let (table, _) = self.expect_ident()?;
            self.expect_kw("SET")?;
            let (col, _) = self.expect_ident()?;
            self.expect_sym("=")?;
            let val = self.parse_literal()?;
            let filter = if self.eat_kw("WHERE") {
                Some(self.parse_expr()?)
            } else {
                None
            };
            return Ok(RelStmt::Update {
                table,
                col,
                val,
                filter,
            });
        }
        if self.eat_kw("DELETE") {
            self.expect_kw("FROM")?;
            let (table, _) = self.expect_ident()?;
            let filter = if self.eat_kw("WHERE") {
                Some(self.parse_expr()?)
            } else {
                None
            };
            return Ok(RelStmt::Delete { table, filter });
        }
        Ok(RelStmt::Select(self.parse_select()?))
    }

    fn parse_select(&mut self) -> Result<SelectQuery, RelError> {
        let mut ctes = Vec::new();
        if self.eat_kw("WITH") {
            loop {
                let (cte_name, _) = self.expect_ident()?;
                self.expect_kw("AS")?;
                self.expect_sym("(")?;
                let sub = self.parse_select()?;
                self.expect_sym(")")?;
                ctes.push((cte_name, sub));
                if !self.eat_sym(",") {
                    break;
                }
            }
        }
        self.expect_kw("SELECT")?;
        let mut items = Vec::new();
        loop {
            if self.eat_sym("*") {
                items.push(SelectItem {
                    expr: RExpr::Col {
                        table: None,
                        name: "*".to_string(),
                        span: self.peek().span(),
                    },
                    alias: None,
                });
            } else {
                let expr = self.parse_expr()?;
                let alias = if self.eat_kw("AS") {
                    Some(self.expect_ident()?.0)
                } else {
                    None
                };
                items.push(SelectItem { expr, alias });
            }
            if !self.eat_sym(",") {
                break;
            }
        }

        self.expect_kw("FROM")?;
        let (from_table, _) = self.expect_ident()?;

        let mut joins = Vec::new();
        while self.is_kw("JOIN") || self.is_kw("INNER") || self.is_kw("LEFT") {
            let left_join = if self.eat_kw("LEFT") {
                let _ = self.eat_kw("OUTER");
                self.expect_kw("JOIN")?;
                true
            } else {
                let _ = self.eat_kw("INNER");
                self.expect_kw("JOIN")?;
                false
            };
            let (table, _) = self.expect_ident()?;
            self.expect_kw("ON")?;
            let left_col = self.parse_qual_col()?;
            self.expect_sym("=")?;
            let right_col = self.parse_qual_col()?;
            joins.push(JoinClause {
                left_join,
                table,
                left_col,
                right_col,
            });
        }

        let filter = if self.eat_kw("WHERE") {
            Some(self.parse_expr()?)
        } else {
            None
        };

        let mut group_by = Vec::new();
        if self.eat_kw("GROUP") {
            self.expect_kw("BY")?;
            loop {
                group_by.push(self.expect_ident()?.0);
                if !self.eat_sym(",") {
                    break;
                }
            }
        }

        let mut order_by = None;
        if self.eat_kw("ORDER") {
            self.expect_kw("BY")?;
            let (col, _) = self.expect_ident()?;
            let desc = if self.eat_kw("DESC") {
                true
            } else {
                let _ = self.eat_kw("ASC");
                false
            };
            order_by = Some((col, desc));
        }

        let limit = if self.eat_kw("LIMIT") {
            if let (SqlValue::Int(n), _) = self.parse_literal()? {
                Some(n.max(0) as usize)
            } else {
                None
            }
        } else {
            None
        };

        Ok(SelectQuery {
            ctes,
            items,
            from_table,
            joins,
            filter,
            group_by,
            order_by,
            limit,
        })
    }

    fn parse_qual_col(&mut self) -> Result<(Option<String>, String), RelError> {
        let (first, _) = self.expect_ident()?;
        if self.eat_sym(".") {
            let (second, _) = self.expect_ident()?;
            Ok((Some(first), second))
        } else {
            Ok((None, first))
        }
    }

    fn parse_expr(&mut self) -> Result<RExpr, RelError> {
        let mut left = self.parse_cmp()?;
        while self.is_kw("AND") || self.is_kw("OR") {
            let op = self.expect_ident()?.0.to_ascii_uppercase();
            let right = self.parse_cmp()?;
            left = RExpr::BinOp {
                left: Box::new(left),
                op,
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_cmp(&mut self) -> Result<RExpr, RelError> {
        let mut left = self.parse_add()?;
        loop {
            let op = match self.peek() {
                RelTok::Sym(s, _) if matches!(s.as_str(), "=" | "!=" | "<" | "<=" | ">" | ">=") => {
                    let s = s.clone();
                    self.next();
                    s
                }
                _ => break,
            };
            let right = self.parse_add()?;
            left = RExpr::BinOp {
                left: Box::new(left),
                op,
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_add(&mut self) -> Result<RExpr, RelError> {
        let mut left = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                RelTok::Sym(s, _) if s == "+" || s == "-" => {
                    let s = s.clone();
                    self.next();
                    s
                }
                _ => break,
            };
            let right = self.parse_mul()?;
            left = RExpr::BinOp {
                left: Box::new(left),
                op,
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_mul(&mut self) -> Result<RExpr, RelError> {
        let mut left = self.parse_atom()?;
        loop {
            let op = match self.peek() {
                RelTok::Sym(s, _) if s == "*" || s == "/" => {
                    let s = s.clone();
                    self.next();
                    s
                }
                _ => break,
            };
            let right = self.parse_atom()?;
            left = RExpr::BinOp {
                left: Box::new(left),
                op,
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_atom(&mut self) -> Result<RExpr, RelError> {
        if self.eat_sym("(") {
            let e = self.parse_expr()?;
            self.expect_sym(")")?;
            return Ok(e);
        }
        match self.peek().clone() {
            RelTok::Str(_, _) | RelTok::Num(_, _) => {
                let (v, sp) = self.parse_literal()?;
                Ok(RExpr::Literal(v, sp))
            }
            RelTok::Word(w, sp)
                if w.eq_ignore_ascii_case("TRUE")
                    || w.eq_ignore_ascii_case("FALSE")
                    || w.eq_ignore_ascii_case("NULL") =>
            {
                let (v, _) = self.parse_literal()?;
                Ok(RExpr::Literal(v, sp))
            }
            RelTok::Word(w, sp) => {
                self.next();
                if self.eat_sym("(") {
                    let mut args = Vec::new();
                    if !self.eat_sym(")") {
                        loop {
                            if self.eat_sym("*") {
                                args.push(RExpr::Col {
                                    table: None,
                                    name: "*".to_string(),
                                    span: self.peek().span(),
                                });
                            } else {
                                args.push(self.parse_expr()?);
                            }
                            if !self.eat_sym(",") {
                                break;
                            }
                        }
                        self.expect_sym(")")?;
                    }
                    if self.eat_kw("OVER") {
                        self.expect_sym("(")?;
                        let mut partition_by = None;
                        let mut order_by = None;
                        if self.eat_kw("PARTITION") {
                            self.expect_kw("BY")?;
                            partition_by = Some(self.expect_ident()?.0);
                        }
                        if self.eat_kw("ORDER") {
                            self.expect_kw("BY")?;
                            let (ocol, _) = self.expect_ident()?;
                            let desc = if self.eat_kw("DESC") {
                                true
                            } else {
                                let _ = self.eat_kw("ASC");
                                false
                            };
                            order_by = Some((ocol, desc));
                        }
                        self.expect_sym(")")?;
                        return Ok(RExpr::Window {
                            func: w.to_ascii_uppercase(),
                            arg: args.into_iter().next().map(Box::new),
                            partition_by,
                            order_by,
                        });
                    }
                    return Ok(RExpr::Call {
                        name: w.to_ascii_uppercase(),
                        args,
                        span: sp,
                    });
                }
                if self.eat_sym(".") {
                    let (col, csp) = self.expect_ident()?;
                    Ok(RExpr::Col {
                        table: Some(w),
                        name: col,
                        span: Span::new(sp.start, csp.end),
                    })
                } else {
                    Ok(RExpr::Col {
                        table: None,
                        name: w,
                        span: sp,
                    })
                }
            }
            other => Err(RelError::Syntax {
                message: "expected expression".to_string(),
                span: other.span(),
            }),
        }
    }
}

pub struct RelDb {
    catalog: Catalog,
    tables: BTreeMap<String, TableData>,
    udfs: BTreeMap<String, UdfFn>,
}

impl RelDb {
    pub fn new() -> Self {
        let mut db = Self {
            catalog: Catalog::new(),
            tables: BTreeMap::new(),
            udfs: BTreeMap::new(),
        };
        db.register_udf(
            "UPPER",
            Box::new(|args| match args.first() {
                Some(SqlValue::Text(s)) => Ok(SqlValue::Text(s.to_ascii_uppercase())),
                Some(v) => Ok(v.clone()),
                None => Err(RelError::Runtime("UPPER expects 1 arg".to_string())),
            }),
        );
        db.register_udf(
            "LOWER",
            Box::new(|args| match args.first() {
                Some(SqlValue::Text(s)) => Ok(SqlValue::Text(s.to_ascii_lowercase())),
                Some(v) => Ok(v.clone()),
                None => Err(RelError::Runtime("LOWER expects 1 arg".to_string())),
            }),
        );
        db.register_udf(
            "ABS",
            Box::new(|args| match args.first() {
                Some(SqlValue::Int(i)) => Ok(SqlValue::Int(i.abs())),
                Some(SqlValue::Decimal(d)) => Ok(SqlValue::Decimal(d.abs())),
                Some(v) => Ok(v.clone()),
                None => Err(RelError::Runtime("ABS expects 1 arg".to_string())),
            }),
        );
        db.register_udf(
            "COALESCE",
            Box::new(|args| {
                for a in args {
                    if *a != SqlValue::Null {
                        return Ok(a.clone());
                    }
                }
                Ok(SqlValue::Null)
            }),
        );
        db
    }

    pub fn register_udf(&mut self, name: &str, func: UdfFn) {
        self.udfs.insert(name.to_ascii_uppercase(), func);
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn apply_migrations(&mut self, migrations: &[Migration]) -> Result<usize, RelError> {
        let mut applied = 0usize;
        for m in migrations {
            if self.catalog.is_migration_applied(m.version) {
                continue;
            }
            self.execute(&m.up_sql)?;
            if self
                .catalog
                .record_migration(m.version, m.name.clone())
                .map_err(RelError::Catalog)?
            {
                applied += 1;
            }
        }
        Ok(applied)
    }

    pub fn execute(&mut self, sql: &str) -> Result<Vec<RelResult>, RelError> {
        let toks = lex_rel(sql)?;
        let mut parser = RelParser::new(toks);
        let mut results = Vec::new();
        loop {
            while parser.eat_sym(";") {}
            if matches!(parser.peek(), RelTok::Eof(_)) {
                break;
            }
            let stmt = parser.parse_stmt()?;
            results.push(self.exec_stmt(stmt)?);
        }
        Ok(results)
    }

    fn exec_stmt(&mut self, stmt: RelStmt) -> Result<RelResult, RelError> {
        match stmt {
            RelStmt::CreateTable(schema) => {
                let key = schema.name.to_ascii_lowercase();
                let name = schema.name.clone();
                self.catalog
                    .create_table(schema)
                    .map_err(RelError::Catalog)?;
                self.tables.insert(key, TableData { rows: Vec::new() });
                Ok(RelResult::ok(format!("CREATE TABLE {}", name)))
            }
            RelStmt::DropTable(name) => {
                self.catalog.drop_table(&name).map_err(RelError::Catalog)?;
                self.tables.remove(&name.to_ascii_lowercase());
                Ok(RelResult::ok(format!("DROP TABLE {}", name)))
            }
            RelStmt::Insert { table, rows } => {
                let schema = self
                    .catalog
                    .table(&table)
                    .ok_or_else(|| RelError::Bind {
                        message: format!("unknown table '{}'", table),
                        span: Span::new(0, table.len()),
                    })?
                    .clone();
                let mut coerced_rows = Vec::with_capacity(rows.len());
                for raw_row in rows {
                    if raw_row.len() != schema.columns.len() {
                        return Err(RelError::Bind {
                            message: format!(
                                "table '{}' expects {} columns, got {}",
                                table,
                                schema.columns.len(),
                                raw_row.len()
                            ),
                            span: raw_row.first().map(|(_, s)| *s).unwrap_or(Span::new(0, 1)),
                        });
                    }
                    let mut out = Vec::with_capacity(raw_row.len());
                    for ((val, span), col) in raw_row.into_iter().zip(&schema.columns) {
                        if !val.matches_type(col.ty) {
                            return Err(RelError::Bind {
                                message: format!(
                                    "type mismatch for column '{}': expected {:?}",
                                    col.name, col.ty
                                ),
                                span,
                            });
                        }
                        out.push(val.coerce(col.ty).unwrap());
                    }
                    coerced_rows.push(out);
                }
                let count = coerced_rows.len();
                self.tables
                    .get_mut(&table.to_ascii_lowercase())
                    .unwrap()
                    .rows
                    .extend(coerced_rows);
                Ok(RelResult::ok(format!("INSERT {}", count)))
            }
            RelStmt::Update {
                table,
                col,
                val: (raw_val, sp),
                filter,
            } => {
                let schema = self
                    .catalog
                    .table(&table)
                    .ok_or_else(|| RelError::Bind {
                        message: format!("unknown table '{}'", table),
                        span: sp,
                    })?
                    .clone();
                let col_idx = schema.column_index(&col).ok_or_else(|| RelError::Bind {
                    message: format!("unknown column '{}'", col),
                    span: sp,
                })?;
                let coerced = raw_val
                    .coerce(schema.columns[col_idx].ty)
                    .ok_or_else(|| RelError::Bind {
                        message: format!("type mismatch for column '{}'", col),
                        span: sp,
                    })?;
                let cols: Vec<(String, String)> = schema
                    .columns
                    .iter()
                    .map(|c| (schema.name.clone(), c.name.clone()))
                    .collect();
                let mut updated = 0usize;
                let existing = self.tables[&table.to_ascii_lowercase()].rows.clone();
                let mut new_rows = Vec::with_capacity(existing.len());
                for mut row in existing {
                    let keep = match &filter {
                        Some(e) => self.eval_bool(e, &cols, &row)?,
                        None => true,
                    };
                    if keep {
                        row[col_idx] = coerced.clone();
                        updated += 1;
                    }
                    new_rows.push(row);
                }
                self.tables.get_mut(&table.to_ascii_lowercase()).unwrap().rows = new_rows;
                Ok(RelResult::ok(format!("UPDATE {}", updated)))
            }
            RelStmt::Delete { table, filter } => {
                let schema = self
                    .catalog
                    .table(&table)
                    .ok_or_else(|| RelError::Bind {
                        message: format!("unknown table '{}'", table),
                        span: Span::new(0, table.len()),
                    })?
                    .clone();
                let cols: Vec<(String, String)> = schema
                    .columns
                    .iter()
                    .map(|c| (schema.name.clone(), c.name.clone()))
                    .collect();
                let existing = self.tables[&table.to_ascii_lowercase()].rows.clone();
                let mut kept = Vec::new();
                let mut deleted = 0usize;
                for row in existing {
                    let matched = match &filter {
                        Some(e) => self.eval_bool(e, &cols, &row)?,
                        None => true,
                    };
                    if matched {
                        deleted += 1;
                    } else {
                        kept.push(row);
                    }
                }
                self.tables.get_mut(&table.to_ascii_lowercase()).unwrap().rows = kept;
                Ok(RelResult::ok(format!("DELETE {}", deleted)))
            }
            RelStmt::Select(q) => self.exec_select(&q, &BTreeMap::new()),
        }
    }

    fn load_source(
        &self,
        name: &str,
        ctes: &BTreeMap<String, RelResult>,
    ) -> Result<(Vec<(String, String)>, Vec<Vec<SqlValue>>), RelError> {
        let lower = name.to_ascii_lowercase();
        if let Some(cte) = ctes.get(&lower) {
            let cols = cte
                .headers
                .iter()
                .map(|h| (name.to_string(), h.clone()))
                .collect();
            return Ok((cols, cte.rows.clone()));
        }
        let schema = self.catalog.table(name).ok_or_else(|| RelError::Bind {
            message: format!("unknown table '{}'", name),
            span: Span::new(0, name.len()),
        })?;
        let cols = schema
            .columns
            .iter()
            .map(|c| (schema.name.clone(), c.name.clone()))
            .collect();
        let rows = self.tables[&lower].rows.clone();
        Ok((cols, rows))
    }

    fn resolve_col_idx(
        cols: &[(String, String)],
        table: Option<&str>,
        name: &str,
        span: Span,
    ) -> Result<usize, RelError> {
        let mut found = None;
        for (i, (t, c)) in cols.iter().enumerate() {
            let t_ok = match table {
                Some(want) => t.eq_ignore_ascii_case(want),
                None => true,
            };
            if t_ok && c.eq_ignore_ascii_case(name) {
                found = Some(i);
                break;
            }
        }
        found.ok_or_else(|| RelError::Bind {
            message: format!("unknown column '{}'", name),
            span,
        })
    }

    fn exec_select(
        &self,
        query: &SelectQuery,
        parent_ctes: &BTreeMap<String, RelResult>,
    ) -> Result<RelResult, RelError> {
        let mut ctes = parent_ctes.clone();
        for (cte_name, cte_q) in &query.ctes {
            let res = self.exec_select(cte_q, &ctes)?;
            ctes.insert(cte_name.to_ascii_lowercase(), res);
        }

        let (mut cols, mut rows) = self.load_source(&query.from_table, &ctes)?;

        for join in &query.joins {
            let (r_cols, r_rows) = self.load_source(&join.table, &ctes)?;
            let l_idx = Self::resolve_col_idx(
                &cols,
                join.left_col.0.as_deref(),
                &join.left_col.1,
                Span::new(0, 1),
            )?;
            let r_idx = Self::resolve_col_idx(
                &r_cols,
                join.right_col.0.as_deref(),
                &join.right_col.1,
                Span::new(0, 1),
            )?;
            let mut joined = Vec::new();
            for lrow in &rows {
                let mut matched_any = false;
                for rrow in &r_rows {
                    if lrow[l_idx] == rrow[r_idx] {
                        let mut combined = lrow.clone();
                        combined.extend(rrow.iter().cloned());
                        joined.push(combined);
                        matched_any = true;
                    }
                }
                if join.left_join && !matched_any {
                    let mut combined = lrow.clone();
                    combined.extend(std::iter::repeat(SqlValue::Null).take(r_cols.len()));
                    joined.push(combined);
                }
            }
            cols.extend(r_cols);
            rows = joined;
        }

        if let Some(ref f) = query.filter {
            let mut filtered = Vec::new();
            for row in rows {
                if self.eval_bool(f, &cols, &row)? {
                    filtered.push(row);
                }
            }
            rows = filtered;
        }

        let has_agg = query.items.iter().any(|it| Self::is_agg_expr(&it.expr));
        let (headers, mut out_rows) = if !query.group_by.is_empty() || has_agg {
            self.exec_grouped(&query.items, &query.group_by, &cols, &rows)?
        } else {
            self.exec_projected(&query.items, &cols, &rows)?
        };

        if let Some((ref ocol, desc)) = query.order_by {
            let oidx = headers
                .iter()
                .position(|h| h.eq_ignore_ascii_case(ocol))
                .ok_or_else(|| RelError::Bind {
                    message: format!("unknown ORDER BY column '{}'", ocol),
                    span: Span::new(0, ocol.len()),
                })?;
            out_rows.sort_by(|a, b| {
                let ord = a[oidx].cmp_sql(&b[oidx]);
                if desc {
                    ord.reverse()
                } else {
                    ord
                }
            });
        }

        if let Some(n) = query.limit {
            out_rows.truncate(n);
        }

        Ok(RelResult {
            headers,
            rows: out_rows,
            message: None,
        })
    }

    fn is_agg_expr(expr: &RExpr) -> bool {
        match expr {
            RExpr::Call { name, .. } => {
                matches!(name.as_str(), "COUNT" | "SUM" | "AVG" | "MIN" | "MAX")
            }
            _ => false,
        }
    }

    fn exec_grouped(
        &self,
        items: &[SelectItem],
        group_by: &[String],
        cols: &[(String, String)],
        rows: &[Vec<SqlValue>],
    ) -> Result<(Vec<String>, Vec<Vec<SqlValue>>), RelError> {
        let mut g_indices = Vec::new();
        for g in group_by {
            g_indices.push(Self::resolve_col_idx(cols, None, g, Span::new(0, g.len()))?);
        }
        let mut groups: BTreeMap<Vec<String>, Vec<&Vec<SqlValue>>> = BTreeMap::new();
        if rows.is_empty() && group_by.is_empty() {
            groups.insert(Vec::new(), Vec::new());
        } else {
            for row in rows {
                let key: Vec<String> = g_indices.iter().map(|&i| row[i].display()).collect();
                groups.entry(key).or_insert_with(Vec::new).push(row);
            }
        }

        let headers: Vec<String> = items
            .iter()
            .enumerate()
            .map(|(i, it)| it.alias.clone().unwrap_or_else(|| Self::default_header(&it.expr, i)))
            .collect();

        let mut out_rows = Vec::new();
        for grp_rows in groups.values() {
            let mut out_row = Vec::with_capacity(items.len());
            for item in items {
                let val = match &item.expr {
                    RExpr::Call { name, args, .. } if Self::is_agg_expr(&item.expr) => {
                        self.eval_agg(name, args, cols, grp_rows)?
                    }
                    other => match grp_rows.first() {
                        Some(first) => self.eval_expr(other, cols, first)?,
                        None => SqlValue::Null,
                    },
                };
                out_row.push(val);
            }
            out_rows.push(out_row);
        }
        Ok((headers, out_rows))
    }

    fn eval_agg(
        &self,
        name: &str,
        args: &[RExpr],
        cols: &[(String, String)],
        grp_rows: &[&Vec<SqlValue>],
    ) -> Result<SqlValue, RelError> {
        match name {
            "COUNT" => {
                if matches!(args.first(), Some(RExpr::Col { name, .. }) if name == "*") {
                    return Ok(SqlValue::Int(grp_rows.len() as i64));
                }
                let mut c = 0i64;
                for r in grp_rows {
                    if self.eval_expr(&args[0], cols, r)? != SqlValue::Null {
                        c += 1;
                    }
                }
                Ok(SqlValue::Int(c))
            }
            "SUM" => {
                let mut dec_acc: Option<Decimal> = None;
                let mut int_acc = 0i64;
                let mut any_int = false;
                for r in grp_rows {
                    match self.eval_expr(&args[0], cols, r)? {
                        SqlValue::Decimal(d) => {
                            dec_acc = Some(match dec_acc {
                                Some(acc) => acc.add(&d),
                                None => d.add(&Decimal::from_i64(int_acc)),
                            });
                        }
                        SqlValue::Int(i) => {
                            if let Some(ref mut acc) = dec_acc {
                                *acc = acc.add(&Decimal::from_i64(i));
                            } else {
                                int_acc += i;
                                any_int = true;
                            }
                        }
                        _ => {}
                    }
                }
                match dec_acc {
                    Some(d) => Ok(SqlValue::Decimal(d)),
                    None if any_int => Ok(SqlValue::Int(int_acc)),
                    None => Ok(SqlValue::Null),
                }
            }
            "AVG" => {
                let mut sum = Decimal::new(0, 0);
                let mut n = 0i64;
                for r in grp_rows {
                    if let Some(d) = self.eval_expr(&args[0], cols, r)?.as_decimal() {
                        sum = sum.add(&d);
                        n += 1;
                    }
                }
                if n == 0 {
                    Ok(SqlValue::Null)
                } else {
                    Ok(SqlValue::Decimal(
                        sum.div_scaled(&Decimal::from_i64(n), 2).unwrap(),
                    ))
                }
            }
            "MIN" | "MAX" => {
                let mut best: Option<SqlValue> = None;
                for r in grp_rows {
                    let v = self.eval_expr(&args[0], cols, r)?;
                    if v == SqlValue::Null {
                        continue;
                    }
                    best = Some(match best {
                        None => v,
                        Some(b) => {
                            let ord = v.cmp_sql(&b);
                            if (name == "MIN" && ord == std::cmp::Ordering::Less)
                                || (name == "MAX" && ord == std::cmp::Ordering::Greater)
                            {
                                v
                            } else {
                                b
                            }
                        }
                    });
                }
                Ok(best.unwrap_or(SqlValue::Null))
            }
            _ => Err(RelError::Runtime(format!("unknown aggregate {}", name))),
        }
    }

    fn exec_projected(
        &self,
        items: &[SelectItem],
        cols: &[(String, String)],
        rows: &[Vec<SqlValue>],
    ) -> Result<(Vec<String>, Vec<Vec<SqlValue>>), RelError> {
        let mut headers = Vec::new();
        let mut expanded_star = false;
        if items.len() == 1 {
            if let RExpr::Col { name, .. } = &items[0].expr {
                if name == "*" {
                    headers = cols.iter().map(|(_, c)| c.clone()).collect();
                    expanded_star = true;
                }
            }
        }
        if expanded_star {
            return Ok((headers, rows.to_vec()));
        }

        for (i, it) in items.iter().enumerate() {
            headers.push(
                it.alias
                    .clone()
                    .unwrap_or_else(|| Self::default_header(&it.expr, i)),
            );
        }

        let mut col_values: Vec<Vec<SqlValue>> = Vec::with_capacity(items.len());
        for item in items {
            match &item.expr {
                RExpr::Window {
                    func,
                    arg,
                    partition_by,
                    order_by,
                } => {
                    col_values.push(self.eval_window(
                        func,
                        arg.as_deref(),
                        partition_by.as_deref(),
                        order_by.as_ref(),
                        cols,
                        rows,
                    )?);
                }
                expr => {
                    let mut vals = Vec::with_capacity(rows.len());
                    for row in rows {
                        vals.push(self.eval_expr(expr, cols, row)?);
                    }
                    col_values.push(vals);
                }
            }
        }

        let mut out_rows = Vec::with_capacity(rows.len());
        for r_idx in 0..rows.len() {
            let mut row = Vec::with_capacity(items.len());
            for c_vals in &col_values {
                row.push(c_vals[r_idx].clone());
            }
            out_rows.push(row);
        }
        Ok((headers, out_rows))
    }

    fn eval_window(
        &self,
        func: &str,
        arg: Option<&RExpr>,
        partition_by: Option<&str>,
        order_by: Option<&(String, bool)>,
        cols: &[(String, String)],
        rows: &[Vec<SqlValue>],
    ) -> Result<Vec<SqlValue>, RelError> {
        let part_idx = match partition_by {
            Some(p) => Some(Self::resolve_col_idx(cols, None, p, Span::new(0, p.len()))?),
            None => None,
        };
        let ord_idx = match order_by {
            Some((o, desc)) => Some((
                Self::resolve_col_idx(cols, None, o, Span::new(0, o.len()))?,
                *desc,
            )),
            None => None,
        };

        let mut partitions: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, row) in rows.iter().enumerate() {
            let pkey = match part_idx {
                Some(pi) => row[pi].display(),
                None => String::new(),
            };
            partitions.entry(pkey).or_insert_with(Vec::new).push(i);
        }

        let mut out = vec![SqlValue::Null; rows.len()];
        for indices in partitions.values_mut() {
            if let Some((oi, desc)) = ord_idx {
                indices.sort_by(|&a, &b| {
                    let ord = rows[a][oi].cmp_sql(&rows[b][oi]);
                    if desc {
                        ord.reverse()
                    } else {
                        ord
                    }
                });
            }
            match func {
                "ROW_NUMBER" => {
                    for (pos, &row_idx) in indices.iter().enumerate() {
                        out[row_idx] = SqlValue::Int((pos + 1) as i64);
                    }
                }
                "RANK" => {
                    let mut rank = 1i64;
                    for (pos, &row_idx) in indices.iter().enumerate() {
                        if pos > 0 {
                            if let Some((oi, _)) = ord_idx {
                                let prev = indices[pos - 1];
                                if rows[row_idx][oi] != rows[prev][oi] {
                                    rank = (pos + 1) as i64;
                                }
                            } else {
                                rank = (pos + 1) as i64;
                            }
                        }
                        out[row_idx] = SqlValue::Int(rank);
                    }
                }
                "SUM" => {
                    let expr = arg.ok_or_else(|| {
                        RelError::Runtime("SUM() OVER requires an argument".to_string())
                    })?;
                    let mut running = Decimal::new(0, 0);
                    let mut use_dec = false;
                    let mut int_run = 0i64;
                    for &row_idx in indices.iter() {
                        match self.eval_expr(expr, cols, &rows[row_idx])? {
                            SqlValue::Decimal(d) => {
                                if !use_dec {
                                    running = Decimal::from_i64(int_run);
                                    use_dec = true;
                                }
                                running = running.add(&d);
                                out[row_idx] = SqlValue::Decimal(running);
                            }
                            SqlValue::Int(i) => {
                                if use_dec {
                                    running = running.add(&Decimal::from_i64(i));
                                    out[row_idx] = SqlValue::Decimal(running);
                                } else {
                                    int_run += i;
                                    out[row_idx] = SqlValue::Int(int_run);
                                }
                            }
                            _ => out[row_idx] = SqlValue::Null,
                        }
                    }
                }
                _ => return Err(RelError::Runtime(format!("unsupported window {}", func))),
            }
        }
        Ok(out)
    }

    fn default_header(expr: &RExpr, idx: usize) -> String {
        match expr {
            RExpr::Col { name, .. } => name.clone(),
            RExpr::Call { name, .. } => name.to_ascii_lowercase(),
            RExpr::Window { func, .. } => func.to_ascii_lowercase(),
            _ => format!("col_{}", idx),
        }
    }

    fn eval_bool(
        &self,
        expr: &RExpr,
        cols: &[(String, String)],
        row: &[SqlValue],
    ) -> Result<bool, RelError> {
        match self.eval_expr(expr, cols, row)? {
            SqlValue::Bool(b) => Ok(b),
            _ => Ok(false),
        }
    }

    fn eval_expr(
        &self,
        expr: &RExpr,
        cols: &[(String, String)],
        row: &[SqlValue],
    ) -> Result<SqlValue, RelError> {
        match expr {
            RExpr::Literal(v, _) => Ok(v.clone()),
            RExpr::Col { table, name, span } => {
                let idx = Self::resolve_col_idx(cols, table.as_deref(), name, *span)?;
                Ok(row[idx].clone())
            }
            RExpr::Call { name, args, span } => {
                let mut evaluated = Vec::with_capacity(args.len());
                for a in args {
                    evaluated.push(self.eval_expr(a, cols, row)?);
                }
                let func = self.udfs.get(name).ok_or_else(|| RelError::Bind {
                    message: format!("unknown function '{}'", name),
                    span: *span,
                })?;
                func(&evaluated)
            }
            RExpr::BinOp { left, op, right } => {
                let lv = self.eval_expr(left, cols, row)?;
                let rv = self.eval_expr(right, cols, row)?;
                match op.as_str() {
                    "AND" => Ok(SqlValue::Bool(
                        matches!(lv, SqlValue::Bool(true)) && matches!(rv, SqlValue::Bool(true)),
                    )),
                    "OR" => Ok(SqlValue::Bool(
                        matches!(lv, SqlValue::Bool(true)) || matches!(rv, SqlValue::Bool(true)),
                    )),
                    "=" => Ok(SqlValue::Bool(lv.cmp_sql(&rv) == std::cmp::Ordering::Equal)),
                    "!=" => Ok(SqlValue::Bool(lv.cmp_sql(&rv) != std::cmp::Ordering::Equal)),
                    "<" => Ok(SqlValue::Bool(lv.cmp_sql(&rv) == std::cmp::Ordering::Less)),
                    "<=" => Ok(SqlValue::Bool(lv.cmp_sql(&rv) != std::cmp::Ordering::Greater)),
                    ">" => Ok(SqlValue::Bool(lv.cmp_sql(&rv) == std::cmp::Ordering::Greater)),
                    ">=" => Ok(SqlValue::Bool(lv.cmp_sql(&rv) != std::cmp::Ordering::Less)),
                    "+" => match (lv, rv) {
                        (SqlValue::Int(a), SqlValue::Int(b)) => Ok(SqlValue::Int(a + b)),
                        (a, b) => {
                            let da = a.as_decimal().ok_or_else(|| RelError::Runtime("non-numeric +".into()))?;
                            let db = b.as_decimal().ok_or_else(|| RelError::Runtime("non-numeric +".into()))?;
                            Ok(SqlValue::Decimal(da.add(&db)))
                        }
                    },
                    "-" => match (lv, rv) {
                        (SqlValue::Int(a), SqlValue::Int(b)) => Ok(SqlValue::Int(a - b)),
                        (a, b) => {
                            let da = a.as_decimal().ok_or_else(|| RelError::Runtime("non-numeric -".into()))?;
                            let db = b.as_decimal().ok_or_else(|| RelError::Runtime("non-numeric -".into()))?;
                            Ok(SqlValue::Decimal(da.sub(&db)))
                        }
                    },
                    "*" => match (lv, rv) {
                        (SqlValue::Int(a), SqlValue::Int(b)) => Ok(SqlValue::Int(a * b)),
                        (a, b) => {
                            let da = a.as_decimal().ok_or_else(|| RelError::Runtime("non-numeric *".into()))?;
                            let db = b.as_decimal().ok_or_else(|| RelError::Runtime("non-numeric *".into()))?;
                            Ok(SqlValue::Decimal(da.mul(&db)))
                        }
                    },
                    "/" => {
                        let da = lv.as_decimal().ok_or_else(|| RelError::Runtime("non-numeric /".into()))?;
                        let db = rv.as_decimal().ok_or_else(|| RelError::Runtime("non-numeric /".into()))?;
                        let q = da
                            .div_scaled(&db, 2)
                            .ok_or_else(|| RelError::Runtime("division by zero".into()))?;
                        Ok(SqlValue::Decimal(q))
                    }
                    _ => Err(RelError::Runtime(format!("unsupported op {}", op))),
                }
            }
            RExpr::Window { .. } => Err(RelError::Runtime("window outside projection".into())),
        }
    }
    pub fn table_count(&self) -> usize {
        self.tables.len()
    }
}

impl Default for RelDb {
    fn default() -> Self {
        Self::new()
    }
}

const REL_WAL_KEY: &[u8] = b"__michi_rel_sql";

pub fn is_rel_mutating_sql(sql: &str) -> bool {
    let trimmed = sql.trim_start();
    let upper = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CREATE" | "DROP" | "ALTER" | "INSERT" | "UPDATE" | "DELETE"
    )
}

pub fn is_relational_sql(sql: &str) -> bool {
    let trimmed = sql.trim_start();
    let mut parts = trimmed.split_whitespace();
    let first = parts.next().unwrap_or("").to_ascii_uppercase();
    match first.as_str() {
        "CREATE" | "DROP" | "ALTER" | "INSERT" | "UPDATE" | "WITH" => true,
        "DELETE" => {
            let second = parts.next().unwrap_or("").to_ascii_uppercase();
            second == "FROM"
        }
        "SELECT" => {
            let upper = trimmed.to_ascii_uppercase();
            let tokens: Vec<&str> = upper.split_whitespace().collect();
            for w in tokens.windows(2) {
                if w[0] == "FROM" {
                    let tbl = w[1].trim_end_matches(';');
                    if tbl == "KV" {
                        return false;
                    }
                    return true;
                }
            }
            true
        }
        _ => false,
    }
}

pub struct DurableRelDb {
    db: RelDb,
    wal: Option<Wal>,
    replayed_stmts: usize,
}

impl DurableRelDb {
    pub fn in_memory() -> Self {
        Self {
            db: RelDb::new(),
            wal: None,
            replayed_stmts: 0,
        }
    }

    pub fn open(wal_path: &[u8]) -> Result<Self, RelError> {
        let (wal, report) = Wal::open(wal_path, ReplayMode::TruncateTail)
            .map_err(|e| RelError::Runtime(format!("rel wal open failed: {:?}", e)))?;
        let mut db = RelDb::new();
        let mut replayed = 0usize;
        for rec in report.records {
            if let WalOp::Put { key, value } = rec.op {
                if key.as_slice() == REL_WAL_KEY {
                    let sql = String::from_utf8_lossy(&value);
                    db.execute(&sql)?;
                    replayed += 1;
                }
            }
        }
        Ok(Self {
            db,
            wal: Some(wal),
            replayed_stmts: replayed,
        })
    }

    pub fn execute(&mut self, sql: &str) -> Result<Vec<RelResult>, RelError> {
        let res = self.db.execute(sql)?;
        if is_rel_mutating_sql(sql) {
            if let Some(wal) = self.wal.as_mut() {
                wal.append(WalOp::Put {
                    key: REL_WAL_KEY.to_vec(),
                    value: sql.as_bytes().to_vec(),
                })
                .map_err(|e| RelError::Runtime(format!("rel wal append failed: {:?}", e)))?;
            }
        }
        Ok(res)
    }

    pub fn table_count(&self) -> usize {
        self.db.table_count()
    }

    pub fn replayed_stmts(&self) -> usize {
        self.replayed_stmts
    }
}

pub struct FullSqlSelftestReport {
    pub migrations_applied: usize,
    pub idempotent_rerun: usize,
    pub decimal_exact: bool,
    pub join_ok: bool,
    pub cte_window_ok: bool,
    pub udf_ok: bool,
    pub binder_err_ok: bool,
    pub sample_table: String,
}

impl FullSqlSelftestReport {
    pub fn is_ok(&self) -> bool {
        self.migrations_applied == 2
            && self.idempotent_rerun == 0
            && self.decimal_exact
            && self.join_ok
            && self.cte_window_ok
            && self.udf_ok
            && self.binder_err_ok
    }

    pub fn render(&self) -> String {
        format!(
            "{}\nmigrations={} idempotent_rerun={} decimal_exact={} join_ok={} cte_window_ok={} udf_ok={} binder_err_ok={}\n",
            self.sample_table,
            self.migrations_applied,
            self.idempotent_rerun,
            self.decimal_exact,
            self.join_ok,
            self.cte_window_ok,
            self.udf_ok,
            self.binder_err_ok
        )
    }
}

pub fn selftest_full_sql() -> Result<FullSqlSelftestReport, RelError> {
    let mut db = RelDb::new();
    db.register_udf(
        "TAX",
        Box::new(|args| match args.first().and_then(|v| v.as_decimal()) {
            Some(d) => Ok(SqlValue::Decimal(
                d.mul(&Decimal::parse("0.16").unwrap()).rescale(2),
            )),
            None => Err(RelError::Runtime("TAX expects numeric".into())),
        }),
    );

    let migrations = vec![
        Migration {
            version: 1,
            name: "create_users".to_string(),
            up_sql: "CREATE TABLE users (id INT PRIMARY KEY, name TEXT, city TEXT)".to_string(),
        },
        Migration {
            version: 2,
            name: "create_orders".to_string(),
            up_sql: "CREATE TABLE orders (oid INT PRIMARY KEY, user_id INT, amount DECIMAL(10, 2))"
                .to_string(),
        },
    ];
    let migrations_applied = db.apply_migrations(&migrations)?;
    let idempotent_rerun = db.apply_migrations(&migrations)?;

    db.execute(
        "INSERT INTO users VALUES (1, 'ada', 'cdmx'), (2, 'grace', 'cdmx'), (3, 'linus', 'gdl');
         INSERT INTO orders VALUES (10, 1, 0.10), (11, 1, 0.20), (12, 2, 19.95), (13, 3, 40.05);",
    )?;

    let dec_res = db.execute("SELECT SUM(amount) AS total FROM orders WHERE user_id = 1")?;
    let decimal_exact = dec_res[0].rows[0][0] == SqlValue::Decimal(Decimal::parse("0.30").unwrap());

    let join_res = db.execute(
        "SELECT users.city, COUNT(*) AS cnt, SUM(orders.amount) AS rev \
         FROM users INNER JOIN orders ON users.id = orders.user_id \
         GROUP BY city ORDER BY city ASC",
    )?;
    let join_ok = join_res[0].rows.len() == 2
        && join_res[0].rows[0][2] == SqlValue::Decimal(Decimal::parse("20.25").unwrap());

    let cte_win = db.execute(
        "WITH big AS (SELECT users.name, users.city, orders.amount FROM users INNER JOIN orders ON users.id = orders.user_id) \
         SELECT UPPER(name) AS uname, city, amount, TAX(amount) AS tax, \
                ROW_NUMBER() OVER (PARTITION BY city ORDER BY amount DESC) AS rn, \
                SUM(amount) OVER (PARTITION BY city ORDER BY amount DESC) AS running \
         FROM big ORDER BY amount DESC",
    )?;
    let cte_window_ok = cte_win[0].rows.len() == 4
        && cte_win[0].rows[0][4] == SqlValue::Int(1)
        && cte_win[0].rows[0][0] == SqlValue::Text("LINUS".to_string());
    let udf_ok = cte_win[0].rows[0][3] == SqlValue::Decimal(Decimal::parse("6.40").unwrap());
    let sample_table = cte_win[0].render();

    let bad_sql = "INSERT INTO users VALUES ('not-an-int', 'x', 'y')";
    let binder_err_ok = match db.execute(bad_sql) {
        Err(err) => err.render(bad_sql).contains("type mismatch"),
        Ok(_) => false,
    };

    Ok(FullSqlSelftestReport {
        migrations_applied,
        idempotent_rerun,
        decimal_exact,
        join_ok,
        cte_window_ok,
        udf_ok,
        binder_err_ok,
        sample_table,
    })
}

#[cfg(test)]
mod tests {
    use super::selftest_full_sql;

    #[test]
    fn full_sql_ddl_decimal_join_cte_window_udf_and_migrations_pass() {
        let report = selftest_full_sql().unwrap();
        assert!(report.is_ok(), "{}", report.render());
    }
}
