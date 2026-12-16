use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

use crate::rel::RelDb;

const PG_PROTO_V3: u32 = 196_608;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PgQueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub command_tag: String,
}

fn write_msg(stream: &mut TcpStream, tag: u8, body: &[u8]) -> std::io::Result<()> {
    let len = (body.len() + 4) as u32;
    stream.write_all(&[tag])?;
    stream.write_all(&len.to_be_bytes())?;
    stream.write_all(body)?;
    Ok(())
}

fn read_exact_u32(stream: &mut TcpStream) -> std::io::Result<u32> {
    let mut b = [0u8; 4];
    stream.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b))
}

fn read_tagged_msg(stream: &mut TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut tag = [0u8; 1];
    stream.read_exact(&mut tag)?;
    let len = read_exact_u32(stream)? as usize;
    if len < 4 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid pg message len",
        ));
    }
    let mut body = vec![0u8; len - 4];
    stream.read_exact(&mut body)?;
    Ok((tag[0], body))
}

fn send_row_description(stream: &mut TcpStream, headers: &[String]) -> std::io::Result<()> {
    let mut body = Vec::new();
    body.extend_from_slice(&(headers.len() as u16).to_be_bytes());
    for h in headers {
        body.extend_from_slice(h.as_bytes());
        body.push(0);
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&0u16.to_be_bytes());
        body.extend_from_slice(&25u32.to_be_bytes());
        body.extend_from_slice(&(-1i16).to_be_bytes());
        body.extend_from_slice(&(-1i32).to_be_bytes());
        body.extend_from_slice(&0u16.to_be_bytes());
    }
    write_msg(stream, b'T', &body)
}

fn send_data_row(stream: &mut TcpStream, row: &[String]) -> std::io::Result<()> {
    let mut body = Vec::new();
    body.extend_from_slice(&(row.len() as u16).to_be_bytes());
    for cell in row {
        if cell == "NULL" {
            body.extend_from_slice(&(-1i32).to_be_bytes());
        } else {
            body.extend_from_slice(&(cell.len() as i32).to_be_bytes());
            body.extend_from_slice(cell.as_bytes());
        }
    }
    write_msg(stream, b'D', &body)
}

fn send_error(stream: &mut TcpStream, msg: &str) -> std::io::Result<()> {
    let mut body = Vec::new();
    body.push(b'M');
    body.extend_from_slice(msg.as_bytes());
    body.push(0);
    body.push(0);
    write_msg(stream, b'E', &body)
}

pub fn serve_pgwire_session(mut stream: TcpStream, db: &mut RelDb) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let startup_len = read_exact_u32(&mut stream)? as usize;
    if startup_len < 8 {
        return Ok(());
    }
    let mut rest = vec![0u8; startup_len - 4];
    stream.read_exact(&mut rest)?;
    let proto = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]);
    if proto != PG_PROTO_V3 {
        send_error(&mut stream, "unsupported protocol version")?;
        return Ok(());
    }

    write_msg(&mut stream, b'R', &0u32.to_be_bytes())?;
    write_msg(&mut stream, b'Z', &[b'I'])?;
    stream.flush()?;

    loop {
        let (tag, body) = match read_tagged_msg(&mut stream) {
            Ok(pair) => pair,
            Err(_) => break,
        };
        match tag {
            b'X' => break,
            b'Q' => {
                let sql_bytes = match body.iter().position(|&b| b == 0) {
                    Some(end) => &body[..end],
                    None => &body,
                };
                let sql = String::from_utf8_lossy(sql_bytes).into_owned();
                match db.execute(&sql) {
                    Ok(results) => {
                        for res in results {
                            if let Some(msg) = res.message {
                                let mut cbody = msg.into_bytes();
                                cbody.push(0);
                                write_msg(&mut stream, b'C', &cbody)?;
                            } else {
                                send_row_description(&mut stream, &res.headers)?;
                                for row in &res.rows {
                                    let cells: Vec<String> =
                                        row.iter().map(|v| v.display()).collect();
                                    send_data_row(&mut stream, &cells)?;
                                }
                                let mut cbody = format!("SELECT {}", res.rows.len()).into_bytes();
                                cbody.push(0);
                                write_msg(&mut stream, b'C', &cbody)?;
                            }
                        }
                    }
                    Err(err) => {
                        send_error(&mut stream, &err.render(&sql))?;
                    }
                }
                write_msg(&mut stream, b'Z', &[b'I'])?;
                stream.flush()?;
            }
            _ => {
                send_error(&mut stream, "unsupported message type")?;
                write_msg(&mut stream, b'Z', &[b'I'])?;
                stream.flush()?;
            }
        }
    }
    Ok(())
}

pub struct PgWireClient {
    stream: TcpStream,
}

impl PgWireClient {
    pub fn connect(addr: SocketAddr, user: &str, database: &str) -> std::io::Result<Self> {
        let mut stream = TcpStream::connect(addr)?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));

        let mut body = Vec::new();
        body.extend_from_slice(&PG_PROTO_V3.to_be_bytes());
        body.extend_from_slice(b"user\0");
        body.extend_from_slice(user.as_bytes());
        body.push(0);
        body.extend_from_slice(b"database\0");
        body.extend_from_slice(database.as_bytes());
        body.push(0);
        body.push(0);
        let len = (body.len() + 4) as u32;
        stream.write_all(&len.to_be_bytes())?;
        stream.write_all(&body)?;
        stream.flush()?;

        loop {
            let (tag, _msg) = read_tagged_msg(&mut stream)?;
            if tag == b'Z' {
                break;
            }
        }
        Ok(Self { stream })
    }

    pub fn query(&mut self, sql: &str) -> std::io::Result<PgQueryResult> {
        let mut body = sql.as_bytes().to_vec();
        body.push(0);
        write_msg(&mut self.stream, b'Q', &body)?;
        self.stream.flush()?;

        let mut columns = Vec::new();
        let mut rows = Vec::new();
        let mut command_tag = String::new();

        loop {
            let (tag, msg) = read_tagged_msg(&mut self.stream)?;
            match tag {
                b'T' => {
                    let ncols = u16::from_be_bytes([msg[0], msg[1]]) as usize;
                    let mut pos = 2usize;
                    for _ in 0..ncols {
                        let end = msg[pos..].iter().position(|&b| b == 0).unwrap() + pos;
                        columns.push(String::from_utf8_lossy(&msg[pos..end]).into_owned());
                        pos = end + 1 + 18;
                    }
                }
                b'D' => {
                    let ncols = u16::from_be_bytes([msg[0], msg[1]]) as usize;
                    let mut pos = 2usize;
                    let mut row = Vec::with_capacity(ncols);
                    for _ in 0..ncols {
                        let flen =
                            i32::from_be_bytes([msg[pos], msg[pos + 1], msg[pos + 2], msg[pos + 3]]);
                        pos += 4;
                        if flen < 0 {
                            row.push(None);
                        } else {
                            let ulen = flen as usize;
                            row.push(Some(
                                String::from_utf8_lossy(&msg[pos..pos + ulen]).into_owned(),
                            ));
                            pos += ulen;
                        }
                    }
                    rows.push(row);
                }
                b'C' => {
                    let end = msg.iter().position(|&b| b == 0).unwrap_or(msg.len());
                    command_tag = String::from_utf8_lossy(&msg[..end]).into_owned();
                }
                b'E' => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        String::from_utf8_lossy(&msg).into_owned(),
                    ));
                }
                b'Z' => break,
                _ => {}
            }
        }
        Ok(PgQueryResult {
            columns,
            rows,
            command_tag,
        })
    }

    pub fn close(mut self) {
        let _ = write_msg(&mut self.stream, b'X', &[]);
        let _ = self.stream.flush();
    }
}

pub fn selftest_pgwire() -> std::io::Result<PgQueryResult> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;

    let server = thread::spawn(move || {
        let mut db = RelDb::new();
        if let Ok((stream, _)) = listener.accept() {
            let _ = serve_pgwire_session(stream, &mut db);
        }
    });

    let mut client = PgWireClient::connect(addr, "michi", "michi")?;
    client.query("CREATE TABLE items (id INT PRIMARY KEY, name TEXT, price DECIMAL(10, 2))")?;
    client.query("INSERT INTO items VALUES (1, 'catnip', 0.10), (2, 'yarn', 0.20)")?;
    let res = client.query("SELECT id, name, price FROM items ORDER BY id ASC")?;
    let sum = client.query("SELECT SUM(price) AS total FROM items")?;
    assert_eq!(sum.rows[0][0].as_deref(), Some("0.30"));
    client.close();
    let _ = server.join();
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::selftest_pgwire;

    #[test]
    fn pgwire_v3_tcp_handshake_and_query_roundtrip() {
        let res = selftest_pgwire().unwrap();
        assert_eq!(res.columns, vec!["id", "name", "price"]);
        assert_eq!(res.rows.len(), 2);
        assert_eq!(res.command_tag, "SELECT 2");
    }
}
