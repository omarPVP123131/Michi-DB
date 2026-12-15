use crate::parser::{CmpOp, Column, Expr, Field, Stmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxnAction {
    Begin,
    Commit,
    Rollback,
    Gc,
    Stats,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    PointPut {
        key: String,
        value: String,
    },
    PointGet {
        key: String,
        as_of: Option<u64>,
    },
    PointDelete {
        key: String,
    },
    IndexPointLookup {
        key: String,
        residual: Option<Expr>,
        columns: Vec<Column>,
        as_of: Option<u64>,
    },
    RangeScan {
        start: String,
        end: String,
        residual: Option<Expr>,
        columns: Vec<Column>,
        as_of: Option<u64>,
        order_desc: bool,
        limit: Option<usize>,
    },
    FullScan {
        filter: Option<Expr>,
        columns: Vec<Column>,
        as_of: Option<u64>,
        order_desc: bool,
        limit: Option<usize>,
    },
    TxnControl(TxnAction),
}

fn next_prefix_bound(prefix: &str) -> Option<String> {
    let mut bytes = prefix.as_bytes().to_vec();
    while let Some(last) = bytes.pop() {
        if last < 0xff {
            bytes.push(last + 1);
            return String::from_utf8(bytes).ok();
        }
    }
    None
}

fn extract_key_eq(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Cmp {
            field: Field::Key,
            op: CmpOp::Eq,
            value,
        } => Some(value.clone()),
        Expr::And(a, b) => extract_key_eq(a).or_else(|| extract_key_eq(b)),
        _ => None,
    }
}

fn extract_key_range(expr: &Expr) -> Option<(String, String)> {
    match expr {
        Expr::Cmp {
            field: Field::Key,
            op: CmpOp::Prefix,
            value,
        } => next_prefix_bound(value).map(|end| (value.clone(), end)),
        Expr::Cmp {
            field: Field::Key,
            op: CmpOp::Like,
            value,
        } => {
            if let Some(prefix) = value.strip_suffix('%') {
                if !prefix.is_empty() && !prefix.contains('%') && !prefix.contains('_') {
                    return next_prefix_bound(prefix).map(|end| (prefix.to_string(), end));
                }
            }
            None
        }
        Expr::And(a, b) => {
            if let Some(r) = extract_bounds_pair(a, b).or_else(|| extract_bounds_pair(b, a)) {
                return Some(r);
            }
            extract_key_range(a).or_else(|| extract_key_range(b))
        }
        _ => None,
    }
}

fn extract_bounds_pair(a: &Expr, b: &Expr) -> Option<(String, String)> {
    match (a, b) {
        (
            Expr::Cmp {
                field: Field::Key,
                op: CmpOp::Ge,
                value: start,
            },
            Expr::Cmp {
                field: Field::Key,
                op: CmpOp::Lt,
                value: end,
            },
        ) => Some((start.clone(), end.clone())),
        _ => None,
    }
}

pub fn build_plan(stmt: &Stmt) -> Plan {
    match stmt {
        Stmt::Put { key, value } => Plan::PointPut {
            key: key.clone(),
            value: value.clone(),
        },
        Stmt::Get { key, as_of } => Plan::PointGet {
            key: key.clone(),
            as_of: *as_of,
        },
        Stmt::Delete { key } => Plan::PointDelete { key: key.clone() },
        Stmt::Select {
            columns,
            filter,
            as_of,
            order_desc,
            limit,
        } => {
            if let Some(expr) = filter {
                if let Some(key) = extract_key_eq(expr) {
                    return Plan::IndexPointLookup {
                        key,
                        residual: Some(expr.clone()),
                        columns: columns.clone(),
                        as_of: *as_of,
                    };
                }
                if let Some((start, end)) = extract_key_range(expr) {
                    return Plan::RangeScan {
                        start,
                        end,
                        residual: Some(expr.clone()),
                        columns: columns.clone(),
                        as_of: *as_of,
                        order_desc: *order_desc,
                        limit: *limit,
                    };
                }
            }
            Plan::FullScan {
                filter: filter.clone(),
                columns: columns.clone(),
                as_of: *as_of,
                order_desc: *order_desc,
                limit: *limit,
            }
        }
        Stmt::Explain(inner) => build_plan(inner),
        Stmt::Begin => Plan::TxnControl(TxnAction::Begin),
        Stmt::Commit => Plan::TxnControl(TxnAction::Commit),
        Stmt::Rollback => Plan::TxnControl(TxnAction::Rollback),
        Stmt::Gc => Plan::TxnControl(TxnAction::Gc),
        Stmt::Stats => Plan::TxnControl(TxnAction::Stats),
    }
}

fn fmt_cols(cols: &[Column]) -> String {
    let parts: Vec<&str> = cols
        .iter()
        .map(|c| match c {
            Column::Star => "*",
            Column::Key => "key",
            Column::Value => "value",
        })
        .collect();
    parts.join(", ")
}

fn fmt_as_of(as_of: Option<u64>) -> String {
    match as_of {
        Some(ts) => format!("as_of={}", ts),
        None => "as_of=latest".to_string(),
    }
}

fn fmt_expr(expr: &Expr) -> String {
    match expr {
        Expr::Cmp { field, op, value } => {
            let f = match field {
                Field::Key => "key",
                Field::Value => "value",
            };
            let o = match op {
                CmpOp::Eq => "=",
                CmpOp::Neq => "!=",
                CmpOp::Lt => "<",
                CmpOp::Le => "<=",
                CmpOp::Gt => ">",
                CmpOp::Ge => ">=",
                CmpOp::Prefix => "PREFIX",
                CmpOp::Like => "LIKE",
            };
            format!("{} {} '{}'", f, o, value)
        }
        Expr::And(a, b) => format!("({} AND {})", fmt_expr(a), fmt_expr(b)),
        Expr::Or(a, b) => format!("({} OR {})", fmt_expr(a), fmt_expr(b)),
        Expr::Not(inner) => format!("(NOT {})", fmt_expr(inner)),
    }
}

impl Plan {
    pub fn explain(&self) -> String {
        match self {
            Plan::PointPut { key, .. } => format!("PointPut key='{}' (WAL+SSI)", key),
            Plan::PointGet { key, as_of } => {
                format!("PointGet key='{}' ({})", key, fmt_as_of(*as_of))
            }
            Plan::PointDelete { key } => format!("PointDelete key='{}' (WAL+SSI)", key),
            Plan::IndexPointLookup {
                key,
                residual,
                columns,
                as_of,
            } => {
                let mut lines = vec![format!("Project [{}]", fmt_cols(columns))];
                if let Some(expr) = residual {
                    lines.push(format!("  Filter ({})", fmt_expr(expr)));
                }
                lines.push(format!(
                    "    IndexPointLookup key='{}' ({})",
                    key,
                    fmt_as_of(*as_of)
                ));
                lines.join("\n")
            }
            Plan::RangeScan {
                start,
                end,
                residual,
                columns,
                as_of,
                order_desc,
                limit,
            } => {
                let mut lines = vec![format!("Project [{}]", fmt_cols(columns))];
                if let Some(n) = limit {
                    lines.push(format!("  Limit {}", n));
                }
                if *order_desc {
                    lines.push("  Sort [key DESC]".to_string());
                }
                if let Some(expr) = residual {
                    lines.push(format!("  Filter ({})", fmt_expr(expr)));
                }
                lines.push(format!(
                    "    RangeScan ['{}', '{}') ({})",
                    start,
                    end,
                    fmt_as_of(*as_of)
                ));
                lines.join("\n")
            }
            Plan::FullScan {
                filter,
                columns,
                as_of,
                order_desc,
                limit,
            } => {
                let mut lines = vec![format!("Project [{}]", fmt_cols(columns))];
                if let Some(n) = limit {
                    lines.push(format!("  Limit {}", n));
                }
                if *order_desc {
                    lines.push("  Sort [key DESC]".to_string());
                }
                if let Some(expr) = filter {
                    lines.push(format!("  Filter ({})", fmt_expr(expr)));
                }
                lines.push(format!("    FullScan kv ({})", fmt_as_of(*as_of)));
                lines.join("\n")
            }
            Plan::TxnControl(action) => format!("TxnControl {:?}", action),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_script;

    #[test]
    fn planner_chooses_point_lookup_range_scan_and_full_scan() {
        let p1 = build_plan(&parse_script("SELECT * FROM kv WHERE key = 'u:1'").unwrap()[0]);
        assert!(matches!(p1, Plan::IndexPointLookup { .. }));
        assert!(p1.explain().contains("IndexPointLookup"));

        let p2 = build_plan(&parse_script("SELECT * FROM kv WHERE key LIKE 'u:%'").unwrap()[0]);
        assert!(matches!(p2, Plan::RangeScan { .. }));
        assert!(p2.explain().contains("RangeScan"));

        let p3 = build_plan(&parse_script("SELECT * FROM kv WHERE value = 'ok'").unwrap()[0]);
        assert!(matches!(p3, Plan::FullScan { .. }));
        assert!(p3.explain().contains("FullScan"));
    }
}
