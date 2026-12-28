//! The little of XML-RPC that reading FLRIG takes: a call without parameters over HTTP/1.1, and
//! one plain value back. Shortened from the operator's N3FJP-proxy.

use std::io;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Longest reply taken, headers included. FLRIG's are about 300 bytes.
const MAX_REPLY: usize = 64 * 1024;

#[derive(Debug, PartialEq)]
pub enum Error {
    /// The connection failed or was closed.
    Link(String),
    /// An answer, but not a usable one.
    Reply(String),
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Link(e.to_string())
    }
}

/// Call `method` on an open connection. Gives the value as text (None: the server reports a
/// fault), and whether the connection can be used again.
pub async fn call<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S, host: &str, method: &str) -> Result<(Option<String>, bool), Error> {
    let body = format!("<?xml version=\"1.0\"?>\n<methodCall>\n<methodName>{method}</methodName>\n<params>\n</params>\n</methodCall>\n");
    let request = format!(
        "POST /RPC2 HTTP/1.1\r\nHost: {host}\r\nContent-Type: text/xml\r\nUser-Agent: modem-multiplexer\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(request.as_bytes()).await?;

    let mut buf = Vec::new();
    let header_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if !more(s, &mut buf).await? {
            return Err(Error::Link("the connection was closed".into()));
        }
    };
    let header = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = header.split("\r\n");
    let status = lines.next().unwrap_or("");
    if !status.starts_with("HTTP/1.") || status.split_whitespace().nth(1) != Some("200") {
        return Err(Error::Reply("not an XML-RPC answer".into()));
    }
    let mut keep = status.starts_with("HTTP/1.1");
    let mut length = None;
    for (k, v) in lines.filter_map(|l| l.split_once(':')) {
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            length = Some(v.parse::<usize>().ok().filter(|n| *n <= MAX_REPLY).ok_or_else(|| Error::Reply("an answer of a wrong length".into()))?);
        } else if k.eq_ignore_ascii_case("connection") {
            keep = v.eq_ignore_ascii_case("keep-alive") || (keep && !v.eq_ignore_ascii_case("close"));
        }
    }
    let mut body = buf.split_off(header_end + 4);
    match length {
        Some(n) => {
            while body.len() < n {
                if !more(s, &mut body).await? {
                    return Err(Error::Link("the connection was closed".into()));
                }
            }
            keep &= body.len() == n;
            body.truncate(n);
        }
        None => {
            keep = false;
            while more(s, &mut body).await? {}
        }
    }
    Ok((value(&String::from_utf8_lossy(&body))?, keep))
}

/// Read some more; false at the end of the connection.
async fn more<S: AsyncRead + Unpin>(s: &mut S, buf: &mut Vec<u8>) -> Result<bool, Error> {
    let mut chunk = [0u8; 2048];
    let n = s.read(&mut chunk).await?;
    buf.extend_from_slice(&chunk[..n]);
    if buf.len() > MAX_REPLY {
        return Err(Error::Reply("an answer that is too long".into()));
    }
    Ok(n > 0)
}

/// The value in a response, as text whatever its type; None for a fault.
fn value(body: &str) -> Result<Option<String>, Error> {
    let bad = || Error::Reply("not an XML-RPC answer".into());
    let doc = body.split_once("<methodResponse").ok_or_else(bad)?.1;
    if doc.contains("<fault") {
        return Ok(None);
    }
    let v = doc.split_once("<value>").and_then(|(_, r)| r.split_once("</value>")).ok_or_else(bad)?.0.trim();
    // <value>text</value>, or <value><i4>5</i4></value>
    let text = match v.strip_prefix('<') {
        None => v,
        Some(typed) if typed.ends_with("/>") => "",
        Some(typed) => {
            let (tag, rest) = typed.split_once('>').ok_or_else(bad)?;
            rest.strip_suffix(&format!("</{tag}>")).ok_or_else(bad)?
        }
    };
    if text.contains('<') {
        return Err(bad());
    }
    Ok(Some(text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(inner: &str) -> String {
        format!("<?xml version=\"1.0\"?>\r\n<methodResponse><params><param>\r\n\t<value>{inner}</value>\r\n</param></params></methodResponse>\r\n")
    }

    #[test]
    fn values_of_each_type() {
        for (inner, text) in [
            ("14105000", "14105000"), ("<string>USB-D</string>", "USB-D"), ("<i4>50</i4>", "50"), ("<double>7.5</double>", "7.5"),
            ("", ""), ("<nil/>", ""), ("a &amp;lt; b", "a &lt; b"),
        ] {
            assert_eq!(value(&response(inner)), Ok(Some(text.to_string())), "{inner}");
        }
        assert_eq!(value("<methodResponse><fault><value>x</value></fault></methodResponse>"), Ok(None));
        for bad in ["", "<html>", "<methodResponse><value>1", "<methodResponse><value><array><data></data></array></value>", "<methodResponse><value><i4>1</value>"] {
            assert!(value(bad).is_err(), "{bad}");
        }
    }

    /// The answer to one call when the server sends `reply` and closes.
    async fn answer(reply: String) -> Result<(Option<String>, bool), Error> {
        let (mut us, mut server) = tokio::io::duplex(256 * 1024);
        server.write_all(reply.as_bytes()).await.unwrap();
        server.shutdown().await.unwrap();
        call(&mut us, "127.0.0.1:1", "rig.get_vfo").await
    }

    #[tokio::test]
    async fn http_answers() {
        let body = response("5");
        let ok = |head: &str| format!("{head}\r\n\r\n{body}");
        let n = body.len();
        let five = |keep| Ok((Some("5".to_string()), keep));
        assert_eq!(answer(ok(&format!("HTTP/1.1 200 OK\r\nContent-length: {n}"))).await, five(true));
        assert_eq!(answer(ok(&format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-length: {n}"))).await, five(false));
        assert_eq!(answer(ok("HTTP/1.1 200 OK")).await, five(false));
        assert!(matches!(answer(ok(&format!("HTTP/1.1 500 Oops\r\nContent-length: {n}"))).await, Err(Error::Reply(_))));
        assert!(matches!(answer(ok("HTTP/1.1 200 OK\r\nContent-length: 99999999")).await, Err(Error::Reply(_))));
        assert!(matches!(answer(ok(&format!("HTTP/1.1 200 OK\r\nContent-length: {}", n + 1))).await, Err(Error::Link(_))));
        assert!(matches!(answer("x".repeat(MAX_REPLY + 5000)).await, Err(Error::Reply(_))));
        assert!(matches!(answer(format!("HTTP/1.1 200 OK\r\n\r\n{}", "x".repeat(MAX_REPLY + 5000))).await, Err(Error::Reply(_))));
        assert!(matches!(answer(String::new()).await, Err(Error::Link(_))));
    }
}
