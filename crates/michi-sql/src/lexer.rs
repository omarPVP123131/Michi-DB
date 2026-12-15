#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Put,
    Get,
    Delete,
    Select,
    From,
    Where,
    And,
    Or,
    Not,
    As,
    Of,
    Explain,
    Begin,
    Commit,
    Rollback,
    Order,
    By,
    Asc,
    Desc,
    Limit,
    Like,
    Prefix,
    Gc,
    Stats,
    Ident(String),
    Str(String),
    Number(u64),
    Star,
    Comma,
    Semicolon,
    Eq,
    Neq,
    Lt,
    Le,
    Gt,
    Ge,
    LParen,
    RParen,
    Eof,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexError {
    pub message: String,
    pub span: Span,
}

pub fn render_diagnostic(source: &str, span: Span, message: &str) -> String {
    let start = span.start.min(source.len());
    let end = span.end.max(start + 1).min(source.len().max(start + 1));
    let width = (end - start).max(1);
    let pad = " ".repeat(start);
    let carets = "^".repeat(width);
    format!("error: {}\n  | {}\n  | {}{}", message, source, pad, carets)
}

fn keyword_or_ident(raw: &str) -> TokenKind {
    match raw.to_ascii_uppercase().as_str() {
        "PUT" => TokenKind::Put,
        "GET" => TokenKind::Get,
        "DELETE" => TokenKind::Delete,
        "SELECT" => TokenKind::Select,
        "FROM" => TokenKind::From,
        "WHERE" => TokenKind::Where,
        "AND" => TokenKind::And,
        "OR" => TokenKind::Or,
        "NOT" => TokenKind::Not,
        "AS" => TokenKind::As,
        "OF" => TokenKind::Of,
        "EXPLAIN" => TokenKind::Explain,
        "BEGIN" => TokenKind::Begin,
        "COMMIT" => TokenKind::Commit,
        "ROLLBACK" => TokenKind::Rollback,
        "ORDER" => TokenKind::Order,
        "BY" => TokenKind::By,
        "ASC" => TokenKind::Asc,
        "DESC" => TokenKind::Desc,
        "LIMIT" => TokenKind::Limit,
        "LIKE" => TokenKind::Like,
        "PREFIX" => TokenKind::Prefix,
        "GC" => TokenKind::Gc,
        "STATS" => TokenKind::Stats,
        _ => TokenKind::Ident(raw.to_string()),
    }
}

pub fn tokenize(input: &str) -> Result<Vec<Token>, LexError> {
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut tokens = Vec::new();

    while pos < bytes.len() {
        let b = bytes[pos];
        if b.is_ascii_whitespace() {
            pos += 1;
            continue;
        }
        if b == b'-' && pos + 1 < bytes.len() && bytes[pos + 1] == b'-' {
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }

        let start = pos;
        match b {
            b'*' => {
                pos += 1;
                tokens.push(Token {
                    kind: TokenKind::Star,
                    span: Span::new(start, pos),
                });
            }
            b',' => {
                pos += 1;
                tokens.push(Token {
                    kind: TokenKind::Comma,
                    span: Span::new(start, pos),
                });
            }
            b';' => {
                pos += 1;
                tokens.push(Token {
                    kind: TokenKind::Semicolon,
                    span: Span::new(start, pos),
                });
            }
            b'(' => {
                pos += 1;
                tokens.push(Token {
                    kind: TokenKind::LParen,
                    span: Span::new(start, pos),
                });
            }
            b')' => {
                pos += 1;
                tokens.push(Token {
                    kind: TokenKind::RParen,
                    span: Span::new(start, pos),
                });
            }
            b'=' => {
                pos += 1;
                tokens.push(Token {
                    kind: TokenKind::Eq,
                    span: Span::new(start, pos),
                });
            }
            b'!' => {
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
                    pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::Neq,
                        span: Span::new(start, pos),
                    });
                } else {
                    return Err(LexError {
                        message: "expected '=' after '!'".to_string(),
                        span: Span::new(start, start + 1),
                    });
                }
            }
            b'<' => {
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
                    pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::Le,
                        span: Span::new(start, pos),
                    });
                } else if pos + 1 < bytes.len() && bytes[pos + 1] == b'>' {
                    pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::Neq,
                        span: Span::new(start, pos),
                    });
                } else {
                    pos += 1;
                    tokens.push(Token {
                        kind: TokenKind::Lt,
                        span: Span::new(start, pos),
                    });
                }
            }
            b'>' => {
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
                    pos += 2;
                    tokens.push(Token {
                        kind: TokenKind::Ge,
                        span: Span::new(start, pos),
                    });
                } else {
                    pos += 1;
                    tokens.push(Token {
                        kind: TokenKind::Gt,
                        span: Span::new(start, pos),
                    });
                }
            }
            b'\'' | b'"' => {
                let quote = b;
                pos += 1;
                let mut value = String::new();
                let mut closed = false;
                while pos < bytes.len() {
                    if bytes[pos] == quote {
                        if pos + 1 < bytes.len() && bytes[pos + 1] == quote {
                            value.push(quote as char);
                            pos += 2;
                        } else {
                            pos += 1;
                            closed = true;
                            break;
                        }
                    } else {
                        let ch = input[pos..].chars().next().unwrap();
                        value.push(ch);
                        pos += ch.len_utf8();
                    }
                }
                if !closed {
                    return Err(LexError {
                        message: "unterminated string literal".to_string(),
                        span: Span::new(start, pos),
                    });
                }
                tokens.push(Token {
                    kind: TokenKind::Str(value),
                    span: Span::new(start, pos),
                });
            }
            b'0'..=b'9' => {
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                }
                let text = &input[start..pos];
                let num = text.parse::<u64>().map_err(|_| LexError {
                    message: "integer literal overflow".to_string(),
                    span: Span::new(start, pos),
                })?;
                tokens.push(Token {
                    kind: TokenKind::Number(num),
                    span: Span::new(start, pos),
                });
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric()
                        || bytes[pos] == b'_'
                        || bytes[pos] == b':'
                        || bytes[pos] == b'-')
                {
                    pos += 1;
                }
                let raw = &input[start..pos];
                tokens.push(Token {
                    kind: keyword_or_ident(raw),
                    span: Span::new(start, pos),
                });
            }
            _ => {
                return Err(LexError {
                    message: format!("unexpected character '{}'", input[start..].chars().next().unwrap()),
                    span: Span::new(start, start + 1),
                });
            }
        }
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span::new(pos, pos),
    });
    Ok(tokens)
}

pub fn highlight_ansi(input: &str) -> String {
    let tokens = match tokenize(input) {
        Ok(t) => t,
        Err(_) => return input.to_string(),
    };
    let mut out = String::with_capacity(input.len() + 32);
    let mut cursor = 0usize;
    for tok in tokens {
        if tok.kind == TokenKind::Eof {
            break;
        }
        if tok.span.start > cursor {
            out.push_str(&input[cursor..tok.span.start]);
        }
        let slice = &input[tok.span.start..tok.span.end];
        let color = match tok.kind {
            TokenKind::Put
            | TokenKind::Get
            | TokenKind::Delete
            | TokenKind::Select
            | TokenKind::From
            | TokenKind::Where
            | TokenKind::And
            | TokenKind::Or
            | TokenKind::Not
            | TokenKind::As
            | TokenKind::Of
            | TokenKind::Explain
            | TokenKind::Begin
            | TokenKind::Commit
            | TokenKind::Rollback
            | TokenKind::Order
            | TokenKind::By
            | TokenKind::Asc
            | TokenKind::Desc
            | TokenKind::Limit
            | TokenKind::Like
            | TokenKind::Prefix
            | TokenKind::Gc
            | TokenKind::Stats => Some("\x1b[1;36m"),
            TokenKind::Str(_) => Some("\x1b[32m"),
            TokenKind::Number(_) => Some("\x1b[33m"),
            TokenKind::Eq
            | TokenKind::Neq
            | TokenKind::Lt
            | TokenKind::Le
            | TokenKind::Gt
            | TokenKind::Ge
            | TokenKind::Star => Some("\x1b[35m"),
            _ => None,
        };
        match color {
            Some(code) => {
                out.push_str(code);
                out.push_str(slice);
                out.push_str("\x1b[0m");
            }
            None => out.push_str(slice),
        }
        cursor = tok.span.end;
    }
    if cursor < input.len() {
        out.push_str(&input[cursor..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_select_with_spans_and_highlights() {
        let sql = "SELECT key, value FROM kv WHERE key >= 'a' AND value != 'z' LIMIT 5;";
        let tokens = tokenize(sql).unwrap();
        assert_eq!(tokens[0].kind, TokenKind::Select);
        assert_eq!(tokens[0].span, Span::new(0, 6));
        assert!(tokens.iter().any(|t| t.kind == TokenKind::Number(5)));

        let colored = highlight_ansi(sql);
        assert!(colored.contains("\x1b[1;36mSELECT\x1b[0m"));
        assert!(colored.contains("\x1b[32m'a'\x1b[0m"));
        assert!(colored.contains("\x1b[33m5\x1b[0m"));
    }

    #[test]
    fn unterminated_string_produces_span_diagnostic() {
        let src = "PUT 'k' 'unterminated";
        let err = tokenize(src).unwrap_err();
        let rendered = render_diagnostic(src, err.span, &err.message);
        assert!(rendered.contains("unterminated string literal"));
        assert!(rendered.contains('^'));
    }
}
