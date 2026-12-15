use crate::lexer::{render_diagnostic, tokenize, LexError, Span, Token, TokenKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Star,
    Key,
    Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Key,
    Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    Prefix,
    Like,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    Cmp {
        field: Field,
        op: CmpOp,
        value: String,
    },
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stmt {
    Put {
        key: String,
        value: String,
    },
    Get {
        key: String,
        as_of: Option<u64>,
    },
    Delete {
        key: String,
    },
    Select {
        columns: Vec<Column>,
        filter: Option<Expr>,
        as_of: Option<u64>,
        order_desc: bool,
        limit: Option<usize>,
    },
    Explain(Box<Stmt>),
    Begin,
    Commit,
    Rollback,
    Gc,
    Stats,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub span: Span,
}

impl ParseError {
    pub fn render(&self, source: &str) -> String {
        render_diagnostic(source, self.span, &self.message)
    }
}

impl From<LexError> for ParseError {
    fn from(err: LexError) -> Self {
        Self {
            message: err.message,
            span: err.span,
        }
    }
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> Token {
        let tok = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if &self.peek().kind == kind {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: TokenKind, label: &str) -> Result<Token, ParseError> {
        let tok = self.peek().clone();
        if tok.kind == expected {
            self.advance();
            Ok(tok)
        } else {
            Err(ParseError {
                message: format!("expected {}", label),
                span: tok.span,
            })
        }
    }

    fn parse_string_or_ident(&mut self, label: &str) -> Result<String, ParseError> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Str(s) | TokenKind::Ident(s) => {
                self.advance();
                Ok(s)
            }
            TokenKind::Number(n) => {
                self.advance();
                Ok(n.to_string())
            }
            _ => Err(ParseError {
                message: format!("expected {}", label),
                span: tok.span,
            }),
        }
    }

    fn parse_as_of_opt(&mut self) -> Result<Option<u64>, ParseError> {
        if !self.eat(&TokenKind::As) {
            return Ok(None);
        }
        self.expect(TokenKind::Of, "'OF' after 'AS'")?;
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Number(ts) => {
                self.advance();
                Ok(Some(ts))
            }
            _ => Err(ParseError {
                message: "expected timestamp integer after 'AS OF'".to_string(),
                span: tok.span,
            }),
        }
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ParseError> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Explain => {
                self.advance();
                let inner = self.parse_stmt()?;
                Ok(Stmt::Explain(Box::new(inner)))
            }
            TokenKind::Put => {
                self.advance();
                let key = self.parse_string_or_ident("key")?;
                let _ = self.eat(&TokenKind::Eq);
                let _ = self.eat(&TokenKind::Comma);
                let value = self.parse_string_or_ident("value")?;
                Ok(Stmt::Put { key, value })
            }
            TokenKind::Get => {
                self.advance();
                let key = self.parse_string_or_ident("key")?;
                let as_of = self.parse_as_of_opt()?;
                Ok(Stmt::Get { key, as_of })
            }
            TokenKind::Delete => {
                self.advance();
                let key = self.parse_string_or_ident("key")?;
                Ok(Stmt::Delete { key })
            }
            TokenKind::Select => self.parse_select(),
            TokenKind::Begin => {
                self.advance();
                Ok(Stmt::Begin)
            }
            TokenKind::Commit => {
                self.advance();
                Ok(Stmt::Commit)
            }
            TokenKind::Rollback => {
                self.advance();
                Ok(Stmt::Rollback)
            }
            TokenKind::Gc => {
                self.advance();
                Ok(Stmt::Gc)
            }
            TokenKind::Stats => {
                self.advance();
                Ok(Stmt::Stats)
            }
            _ => Err(ParseError {
                message: "expected statement (PUT, GET, DELETE, SELECT, EXPLAIN, BEGIN, COMMIT, ROLLBACK, GC, STATS)".to_string(),
                span: tok.span,
            }),
        }
    }

    fn parse_select(&mut self) -> Result<Stmt, ParseError> {
        self.expect(TokenKind::Select, "'SELECT'")?;
        let mut columns = Vec::new();
        loop {
            let tok = self.peek().clone();
            match tok.kind {
                TokenKind::Star => {
                    self.advance();
                    columns.push(Column::Star);
                }
                TokenKind::Ident(ref name) => match name.to_ascii_lowercase().as_str() {
                    "key" => {
                        self.advance();
                        columns.push(Column::Key);
                    }
                    "value" => {
                        self.advance();
                        columns.push(Column::Value);
                    }
                    _ => {
                        return Err(ParseError {
                            message: format!("unknown column '{}' (use *, key, or value)", name),
                            span: tok.span,
                        });
                    }
                },
                _ => {
                    return Err(ParseError {
                        message: "expected column (*, key, or value)".to_string(),
                        span: tok.span,
                    });
                }
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }

        if self.eat(&TokenKind::From) {
            let tbl = self.parse_string_or_ident("table name 'kv'")?;
            if !tbl.eq_ignore_ascii_case("kv") {
                return Err(ParseError {
                    message: format!("unknown table '{}' (only 'kv' exists in thin SQL)", tbl),
                    span: self.peek().span,
                });
            }
        }

        let as_of = self.parse_as_of_opt()?;

        let filter = if self.eat(&TokenKind::Where) {
            Some(self.parse_or()?)
        } else {
            None
        };

        let mut order_desc = false;
        if self.eat(&TokenKind::Order) {
            self.expect(TokenKind::By, "'BY' after 'ORDER'")?;
            let col = self.parse_string_or_ident("column 'key'")?;
            if !col.eq_ignore_ascii_case("key") {
                return Err(ParseError {
                    message: "ORDER BY only supports 'key' in thin SQL".to_string(),
                    span: self.peek().span,
                });
            }
            if self.eat(&TokenKind::Desc) {
                order_desc = true;
            } else {
                let _ = self.eat(&TokenKind::Asc);
            }
        }

        let limit = if self.eat(&TokenKind::Limit) {
            let tok = self.peek().clone();
            match tok.kind {
                TokenKind::Number(n) => {
                    self.advance();
                    Some(n as usize)
                }
                _ => {
                    return Err(ParseError {
                        message: "expected integer after 'LIMIT'".to_string(),
                        span: tok.span,
                    });
                }
            }
        } else {
            None
        };

        Ok(Stmt::Select {
            columns,
            filter,
            as_of,
            order_desc,
            limit,
        })
    }

    fn parse_or(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_and()?;
        while self.eat(&TokenKind::Or) {
            let right = self.parse_and()?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_not()?;
        while self.eat(&TokenKind::And) {
            let right = self.parse_not()?;
            left = Expr::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_not(&mut self) -> Result<Expr, ParseError> {
        if self.eat(&TokenKind::Not) {
            let inner = self.parse_not()?;
            Ok(Expr::Not(Box::new(inner)))
        } else {
            self.parse_primary()
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        if self.eat(&TokenKind::LParen) {
            let expr = self.parse_or()?;
            self.expect(TokenKind::RParen, "')'")?;
            return Ok(expr);
        }
        let field_tok = self.peek().clone();
        let field = match field_tok.kind {
            TokenKind::Ident(ref name) if name.eq_ignore_ascii_case("key") => {
                self.advance();
                Field::Key
            }
            TokenKind::Ident(ref name) if name.eq_ignore_ascii_case("value") => {
                self.advance();
                Field::Value
            }
            _ => {
                return Err(ParseError {
                    message: "expected field 'key' or 'value' in predicate".to_string(),
                    span: field_tok.span,
                });
            }
        };

        let op_tok = self.peek().clone();
        let op = match op_tok.kind {
            TokenKind::Eq => CmpOp::Eq,
            TokenKind::Neq => CmpOp::Neq,
            TokenKind::Lt => CmpOp::Lt,
            TokenKind::Le => CmpOp::Le,
            TokenKind::Gt => CmpOp::Gt,
            TokenKind::Ge => CmpOp::Ge,
            TokenKind::Prefix => CmpOp::Prefix,
            TokenKind::Like => CmpOp::Like,
            _ => {
                return Err(ParseError {
                    message: "expected comparison operator (=, !=, <, <=, >, >=, LIKE, PREFIX)"
                        .to_string(),
                    span: op_tok.span,
                });
            }
        };
        self.advance();
        let value = self.parse_string_or_ident("literal value")?;
        Ok(Expr::Cmp { field, op, value })
    }
}

pub fn parse_script(input: &str) -> Result<Vec<Stmt>, ParseError> {
    let tokens = tokenize(input)?;
    let mut parser = Parser::new(tokens);
    let mut stmts = Vec::new();
    loop {
        while parser.eat(&TokenKind::Semicolon) {}
        if parser.peek().kind == TokenKind::Eof {
            break;
        }
        let stmt = parser.parse_stmt()?;
        stmts.push(stmt);
        if parser.peek().kind != TokenKind::Eof && !parser.eat(&TokenKind::Semicolon) {
            return Err(ParseError {
                message: "expected ';' or end of statement".to_string(),
                span: parser.peek().span,
            });
        }
    }
    Ok(stmts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_put_get_select_explain_and_txns() {
        let script = "BEGIN; PUT 'u:1' 'ada'; GET 'u:1'; EXPLAIN SELECT key, value FROM kv AS OF 5 WHERE key LIKE 'u:%' AND NOT value = 'x' ORDER BY key DESC LIMIT 10; COMMIT;";
        let stmts = parse_script(script).unwrap();
        assert_eq!(stmts.len(), 5);
        assert_eq!(stmts[0], Stmt::Begin);
        assert_eq!(
            stmts[1],
            Stmt::Put {
                key: "u:1".to_string(),
                value: "ada".to_string()
            }
        );
        assert!(matches!(stmts[3], Stmt::Explain(_)));
        assert_eq!(stmts[4], Stmt::Commit);
    }

    #[test]
    fn invalid_column_yields_span_error() {
        let src = "SELECT bogus FROM kv";
        let err = parse_script(src).unwrap_err();
        let diag = err.render(src);
        assert!(diag.contains("unknown column 'bogus'"));
        assert!(diag.contains("^^^^^"));
    }
}
