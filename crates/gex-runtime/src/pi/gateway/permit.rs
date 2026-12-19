//! Guard the next HTTP request even if Codex starts it before the supervisor
//! sees a rejected native-tool event. Every connection shares one allowance.
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;

pub(super) struct Permits(Mutex<(bool, UnixStream)>);
impl Permits {
    pub(super) fn new(socket: UnixStream) -> Self {
        Self(Mutex::new((true, socket)))
    }
    fn take(&self) -> io::Result<()> {
        let mut grant = self.0.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
        if std::mem::take(&mut grant.0) {
            return Ok(());
        }
        let mut token = [0];
        grant.1.read_exact(&mut token)?;
        if token != [1] {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }
    pub(super) fn forward(&self, stream: impl Read, mut out: impl Write) -> io::Result<()> {
        let mut input = BufReader::new(stream);
        loop {
            let Some((header, len)) = head(&mut input)? else {
                return Ok(());
            };
            self.take()?;
            out.write_all(&header)?;
            if io::copy(&mut input.by_ref().take(len), &mut out)? != len {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }
}

// Only the pinned local Responses client's length-framed POST is supported.
// Never forward an unparsed tail on a persistent connection.
pub(super) fn head(input: &mut impl BufRead) -> io::Result<Option<(Vec<u8>, u64)>> {
    let mut h = vec![];
    let bad = io::ErrorKind::InvalidData;
    let mut body = None;
    loop {
        let start = h.len();
        let n = input
            .by_ref()
            .take(65536 - start as u64)
            .read_until(b'\n', &mut h)?;
        if n == 0 && start == 0 {
            return Ok(None);
        }
        let line = h[start..].strip_suffix(b"\r\n").ok_or(bad)?;
        if start == 0 {
            if line != b"POST /v1/responses HTTP/1.1" {
                return Err(bad.into());
            }
            continue;
        }
        if line.is_empty() {
            return Ok(Some((h, body.ok_or(bad)?)));
        }
        let (key, value) = std::str::from_utf8(line)
            .map_err(|_| bad)?
            .split_once(':')
            .ok_or(bad)?;
        if value.bytes().any(|b| b.is_ascii_control() && b != b'\t')
            || key.is_empty()
            || !key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
            || key.eq_ignore_ascii_case("transfer-encoding")
        {
            return Err(bad.into());
        }
        if key.eq_ignore_ascii_case("content-length") {
            let n = value.trim_matches([' ', '\t']);
            if body.is_some() || !n.bytes().all(|c| c.is_ascii_digit()) {
                return Err(bad.into());
            }
            body = Some(n.parse::<u64>().map_err(|_| bad)?);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const POST: &[u8] = b"POST /v1/responses HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}";
    #[test]
    fn every_request_requires_a_grant_across_reconnects_and_keepalive() -> io::Result<()> {
        let (mut host, local) = UnixStream::pair()?;
        let permits = Permits::new(local);
        let mut out = vec![];
        host.write_all(&[1])?;
        drop(host);
        let two = POST.repeat(2);
        permits.forward(&two[..], &mut out)?;
        assert_eq!(out, two);
        assert!(permits.forward(POST, &mut out).is_err());
        assert_eq!(out, two);
        let (host, local) = UnixStream::pair()?;
        drop(host);
        let mut out = vec![];
        assert!(Permits::new(local).forward(&two[..], &mut out).is_err());
        assert_eq!(out, POST);
        Ok(())
    }
    #[test]
    fn ambiguous_framing_never_reaches_the_endpoint() -> io::Result<()> {
        for field in [
            "",
            "content-length: 1\r\nContent-Length: 1",
            "Content-Length : 1",
            "Content-Length: 1\r\nTransfer-Encoding: chunked",
            "Content-Length: +1",
            "X-Trace: ok\rTransfer-Encoding: chunked\r\nContent-Length: 1",
        ] {
            let (_host, local) = UnixStream::pair()?;
            let mut out = vec![];
            let data = format!("POST /v1/responses HTTP/1.1\r\n{field}\r\n\r\nx");
            assert!(
                Permits::new(local)
                    .forward(data.as_bytes(), &mut out)
                    .is_err()
            );
            assert!(out.is_empty());
        }
        Ok(())
    }
}
