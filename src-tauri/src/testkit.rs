//! Minimal HTTP/1.1 server for tests, benchmarks and playback checks.
//! Records every request (path, headers, hit count) and answers through a
//! handler. Supports fixed and chunked bodies, redirects, custom headers and
//! deliberately interrupted responses. Not used by the application itself.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    /// Path without the query string.
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    /// How many times this path was requested before this request.
    pub hit: usize,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone())
    }

    pub fn query_param(&self, name: &str) -> Option<String> {
        self.query.split('&').find_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            (k == name).then(|| v.to_owned())
        })
    }
}

pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub chunked: bool,
    /// Close the connection after this many body bytes.
    pub cut_after: Option<usize>,
}

impl Reply {
    pub fn status(status: u16) -> Self {
        Self { status, headers: Vec::new(), body: Vec::new(), chunked: false, cut_after: None }
    }

    pub fn text(status: u16, body: &str) -> Self {
        Self::bytes(status, body.as_bytes().to_vec())
    }

    pub fn bytes(status: u16, body: Vec<u8>) -> Self {
        Self { status, headers: Vec::new(), body, chunked: false, cut_after: None }
    }

    pub fn redirect(status: u16, location: &str) -> Self {
        Self::status(status).header("Location", location)
    }

    #[must_use]
    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.to_owned(), v.to_owned()));
        self
    }

    #[must_use]
    pub fn chunked(mut self) -> Self {
        self.chunked = true;
        self
    }

    #[must_use]
    pub fn cut_after(mut self, n: usize) -> Self {
        self.cut_after = Some(n);
        self
    }
}

type Handler = Arc<dyn Fn(&Request) -> Reply + Send + Sync>;

pub struct TestServer {
    addr: SocketAddr,
    log: Arc<Mutex<Vec<Request>>>,
}

impl TestServer {
    pub async fn start(handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind test server");
        let addr = listener.local_addr().expect("addr");
        let log: Arc<Mutex<Vec<Request>>> = Arc::default();
        let handler: Handler = Arc::new(handler);
        let counts: Arc<Mutex<HashMap<String, usize>>> = Arc::default();
        let task_log = Arc::clone(&log);
        tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = listener.accept().await else { break };
                let (handler, log, counts) = (Arc::clone(&handler), Arc::clone(&task_log), Arc::clone(&counts));
                tokio::spawn(async move {
                    let _ = serve(sock, handler, log, counts).await;
                });
            }
        });
        Self { addr, log }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }

    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn hits(&self, path: &str) -> usize {
        self.log.lock().expect("log").iter().filter(|r| r.path == path).count()
    }

    /// Last request for `path`.
    pub fn request(&self, path: &str) -> Option<Request> {
        self.log.lock().expect("log").iter().rev().find(|r| r.path == path).cloned()
    }

    pub fn requests(&self) -> Vec<Request> {
        self.log.lock().expect("log").clone()
    }
}

async fn serve(
    sock: tokio::net::TcpStream,
    handler: Handler,
    log: Arc<Mutex<Vec<Request>>>,
    counts: Arc<Mutex<HashMap<String, usize>>>,
) -> std::io::Result<()> {
    let (read, mut write) = sock.into_split();
    let mut reader = BufReader::new(read);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or("GET").to_owned();
        let target = parts.next().unwrap_or("/").to_owned();
        let mut headers = Vec::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).await? == 0 {
                return Ok(());
            }
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.push((k.trim().to_owned(), v.trim().to_owned()));
            }
        }
        let (path, query) = match target.split_once('?') {
            Some((p, q)) => (p.to_owned(), q.to_owned()),
            None => (target.clone(), String::new()),
        };
        let hit = {
            let mut c = counts.lock().expect("counts");
            let e = c.entry(path.clone()).or_insert(0);
            *e += 1;
            *e - 1
        };
        let req = Request { method, path, query, headers, hit };
        log.lock().expect("log").push(req.clone());
        let mut reply = handler(&req);
        // Honour "Range: bytes=N-" on plain 200 replies (media players resume with it).
        if reply.status == 200 && !reply.chunked {
            if let Some(start) = req.header("range").and_then(|r| r.strip_prefix("bytes=")?.split('-').next()?.parse::<usize>().ok()) {
                let total = reply.body.len();
                if start < total {
                    reply.status = 206;
                    reply.headers.push(("Content-Range".into(), format!("bytes {start}-{}/{total}", total - 1)));
                    reply.body.drain(..start);
                    reply.cut_after = reply.cut_after.and_then(|c| c.checked_sub(start));
                }
            }
            reply.headers.push(("Accept-Ranges".into(), "bytes".into()));
        }

        let mut head = format!("HTTP/1.1 {} X\r\n", reply.status);
        for (k, v) in &reply.headers {
            head += &format!("{k}: {v}\r\n");
        }
        if reply.chunked {
            head += "Transfer-Encoding: chunked\r\n";
        } else {
            head += &format!("Content-Length: {}\r\n", reply.body.len());
        }
        head += "\r\n";
        write.write_all(head.as_bytes()).await?;
        let body = match reply.cut_after {
            Some(n) => &reply.body[..n.min(reply.body.len())],
            None => &reply.body[..],
        };
        if reply.chunked {
            for chunk in body.chunks(16 * 1024) {
                write.write_all(format!("{:x}\r\n", chunk.len()).as_bytes()).await?;
                write.write_all(chunk).await?;
                write.write_all(b"\r\n").await?;
            }
            if reply.cut_after.is_none() {
                write.write_all(b"0\r\n\r\n").await?;
            }
        } else {
            write.write_all(body).await?;
        }
        write.flush().await?;
        if reply.cut_after.is_some() {
            return Ok(()); // drop the connection mid-body
        }
    }
}
