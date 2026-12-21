//! Desktop-only bounded ingress adapter. miniframework owns parsing, routing
//! and response serialization; this adapter additionally decodes chunked PUT.
//! One request per connection (HTTP/1.1 Connection: close is intentional).
use crate::{Error, Result};
use miniframework::http::{self, Body, Response};
use miniframework::site::Scratch;
use miniframework::Service;
use miniframework::Site;
use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const HEADER_LIMIT: usize = 16 * 1024;

fn line(reader: &mut impl BufRead, remaining: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() {
            return Err(Error::new(400, "unexpected end of request"));
        }
        let n = bytes
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |i| i + 1);
        if out.len() + n > remaining {
            return Err(Error::new(431, "request line or headers too large"));
        }
        out.extend_from_slice(&bytes[..n]);
        reader.consume(n);
        if out.ends_with(b"\n") {
            if !out.ends_with(b"\r\n") {
                return Err(Error::new(400, "CRLF required"));
            }
            return Ok(out);
        }
    }
}

pub fn read_request(
    reader: &mut impl BufRead,
    max: usize,
    mut interim: impl Write,
) -> Result<http::Request> {
    let mut head = line(reader, HEADER_LIMIT)?;
    loop {
        let next = line(reader, HEADER_LIMIT.saturating_sub(head.len()))?;
        let done = next == b"\r\n";
        head.extend(next);
        if done {
            break;
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Request::new(&mut headers);
    parsed
        .parse(&head)
        .map_err(|_| Error::new(400, "invalid HTTP head"))?;
    let method = parsed
        .method
        .ok_or_else(|| Error::new(400, "method required"))?;
    let uri = parsed.path.ok_or_else(|| Error::new(400, "URI required"))?;
    if uri.len() > 4096 {
        return Err(Error::new(414, "URI too long"));
    }
    if !uri.starts_with('/') || uri.contains('#') {
        return Err(Error::new(400, "origin-form URI required"));
    }
    let mut seen = HashSet::new();
    let mut normalized = format!("{method} {uri} HTTP/1.1\r\n").into_bytes();
    let mut length = None;
    let mut chunked = false;
    let mut expect = false;
    if parsed.version != Some(1) {
        return Err(Error::new(400, "HTTP/1.1 required"));
    }
    for header in parsed.headers {
        let name = header.name.to_ascii_lowercase();
        if !seen.insert(name.clone()) {
            return Err(Error::new(400, "duplicate HTTP header"));
        }
        let value = std::str::from_utf8(header.value)
            .map_err(|_| Error::new(400, "invalid HTTP header value"))?
            .trim();
        if value.bytes().any(|b| b < 32 && b != b'\t' || b == 127) {
            return Err(Error::new(400, "invalid HTTP header value"));
        }
        match name.as_str() {
            "transfer-encoding" => {
                if !value.eq_ignore_ascii_case("chunked") {
                    return Err(Error::new(400, "unsupported transfer coding"));
                }
                chunked = true;
            }
            "content-length" => {
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(Error::new(400, "invalid content length"));
                }
                length = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| Error::new(413, "body too large"))?,
                );
            }
            "expect" => {
                if !value.eq_ignore_ascii_case("100-continue") {
                    return Err(Error::new(417, "unsupported expectation"));
                }
                expect = true;
            }
            "connection" => (),
            _ => normalized.extend_from_slice(format!("{}: {value}\r\n", header.name).as_bytes()),
        }
    }
    if chunked && length.is_some() {
        return Err(Error::new(400, "ambiguous request framing"));
    }
    if !seen.contains("host") {
        return Err(Error::new(400, "Host required"));
    }
    if length.unwrap_or(0) > max {
        return Err(Error::new(413, "body too large"));
    }
    // Validate the normalized head with the framework before reading a body.
    let mut check = normalized.clone();
    check.extend_from_slice(b"Content-Length: 0\r\n\r\n");
    http::parse(&check, max).map_err(|s| Error::new(s, "invalid HTTP request"))?;
    if expect {
        interim.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        interim.flush()?;
    }
    let mut body = Vec::new();
    if chunked {
        let mut chunks = 0;
        loop {
            chunks += 1;
            if chunks > 65536 {
                return Err(Error::new(413, "too many chunks"));
            }
            let raw = line(reader, 1024)?;
            let raw = std::str::from_utf8(&raw[..raw.len() - 2])
                .map_err(|_| Error::new(400, "invalid chunk size"))?;
            let size = raw.split(';').next().unwrap();
            if size.is_empty() || !size.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::new(400, "invalid chunk size"));
            }
            let size =
                usize::from_str_radix(size, 16).map_err(|_| Error::new(413, "chunk too large"))?;
            if size > max.saturating_sub(body.len()) {
                return Err(Error::new(413, "body too large"));
            }
            if size == 0 {
                let mut remaining = HEADER_LIMIT;
                loop {
                    let trailer = line(reader, remaining)?;
                    remaining -= trailer.len();
                    if trailer == b"\r\n" {
                        break;
                    }
                    let text = std::str::from_utf8(&trailer)
                        .map_err(|_| Error::new(400, "invalid trailer"))?;
                    let (name, _) = text
                        .split_once(':')
                        .ok_or_else(|| Error::new(400, "invalid trailer"))?;
                    if !name.eq_ignore_ascii_case("digest")
                        && !name.eq_ignore_ascii_case("x-checksum")
                    {
                        return Err(Error::new(400, "unsupported trailer"));
                    }
                }
                break;
            }
            let start = body.len();
            body.resize(start + size, 0);
            reader
                .read_exact(&mut body[start..])
                .map_err(|_| Error::new(400, "incomplete chunk"))?;
            let mut crlf = [0; 2];
            reader.read_exact(&mut crlf)?;
            if crlf != *b"\r\n" {
                return Err(Error::new(400, "invalid chunk delimiter"));
            }
        }
    } else {
        body.resize(length.unwrap_or(0), 0);
        reader
            .read_exact(&mut body)
            .map_err(|_| Error::new(400, "incomplete body"))?;
    }
    normalized.extend_from_slice(
        format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .as_bytes(),
    );
    normalized.extend(body);
    http::parse(&normalized, max)
        .map_err(|s| Error::new(s, "invalid request"))?
        .ok_or_else(|| Error::new(400, "incomplete request"))
}

fn send(stream: &mut TcpStream, mut response: Response) -> io::Result<()> {
    let start = Instant::now();
    let status = response.status;
    let result = (|| {
        while !response.send(stream, Instant::now())? {}
        Ok(())
    })();
    let _ = writeln!(
        io::stderr(),
        "{}",
        serde_json::json!({"event":"http_response","status":status,"send_duration_ms":start.elapsed().as_millis(),"send_ok":result.is_ok()})
    );
    result
}

struct DeadlineStream {
    stream: TcpStream,
    expires: Instant,
}
impl Read for DeadlineStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let remaining = self
            .expires
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(io::ErrorKind::TimedOut)?;
        self.stream
            .set_read_timeout(Some(remaining.min(Duration::from_secs(5))))?;
        self.stream.read(out)
    }
}

pub fn connection<S: Service>(site: &Site<S>, mut stream: TcpStream) -> io::Result<()> {
    // Winsock can inherit nonblocking mode from the listener.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let input = DeadlineStream {
        stream: stream.try_clone()?,
        expires: Instant::now() + Duration::from_secs(15),
    };
    let request = read_request(
        &mut BufReader::new(input),
        site.config.body_limit,
        &mut stream,
    );
    match request {
        Ok(request) if request.header("Host") == site.config.host => {
            let mut scratch = Scratch::new(64 * 1024);
            send(&mut stream, site.respond(&request, false, &mut scratch))
        }
        other => {
            let status = other.err().map_or(400, |e| e.status);
            send(
                &mut stream,
                Response::new(
                    status,
                    &[
                        ("Content-Type", "application/json"),
                        ("Access-Control-Allow-Origin", "*"),
                        ("Cache-Control", "no-store"),
                    ],
                    Body::Owned(b"{\"error\":\"invalid HTTP request\"}".to_vec()),
                    false,
                    true,
                ),
            )
        }
    }
}

pub fn serve<S: Service>(
    site: Arc<Site<S>>,
    listener: TcpListener,
    shutdown: Arc<AtomicBool>,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let (tx, rx) = mpsc::sync_channel::<TcpStream>(16);
    let rx = Arc::new(Mutex::new(rx));
    // Fixed worker pool bounds open connections and per-request memory.
    let mut workers = Vec::new();
    for _ in 0..8 {
        let site = site.clone();
        let rx = rx.clone();
        workers.push(std::thread::spawn(move || loop {
            let stream = rx.lock().unwrap().recv();
            match stream {
                Ok(stream) => {
                    let _ = connection(&site, stream);
                }
                Err(_) => break,
            }
        }));
    }
    while !shutdown.load(Ordering::Relaxed) {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            Err(e) => return Err(e),
        };
        if let Err(mpsc::TrySendError::Full(mut stream)) = tx.try_send(stream) {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            let _ = send(
                &mut stream,
                Response::new(
                    503,
                    &[("Retry-After", "1"), ("Access-Control-Allow-Origin", "*")],
                    Body::Flash(b"busy"),
                    false,
                    true,
                ),
            );
        }
    }
    drop(tx);
    for worker in workers {
        worker
            .join()
            .map_err(|_| io::Error::other("HTTP worker panicked"))?;
    }
    Ok(())
}
