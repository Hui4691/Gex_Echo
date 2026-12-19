//! The stdio helper lives in this run's mount namespace. Its only host
//! capability is a newly created socket in the run's private directory.
//! Match a call reported by Pi before dispatching. Never trust the helper
//! to report the client's identity, state, or final result.
use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
};

pub const TOOLS: [&str; 5] = [
    "search_knowledge",
    "search_code",
    "read_source",
    "read_skill",
    "submit_gate",
];
pub type Handler<'a> = dyn FnMut(&Value, &str, &Value) -> Result<Value> + 'a;
pub struct Bridge<'a> {
    socket: UnixListener,
    peer: Option<BufReader<UnixStream>>,
    dispatch: &'a mut Handler<'a>,
}
impl<'a> Bridge<'a> {
    pub(super) fn start(
        root: &Path,
        cmd: &mut Command,
        dispatch: &'a mut Handler<'a>,
        stage: bool,
        phase: &str,
    ) -> Result<Self> {
        let exit = if stage { "stage" } else { "final" };
        let servers = json!({"mcpServers":{"gex":{"command":"/trial","args":["snapshot",phase,exit],"cwd":"/agent","exposure":"direct"}}});
        create_once(&root.join("mcp.json"), servers.to_string().as_bytes())?;
        let names = TOOLS
            .iter()
            .take(if stage { 5 } else { 4 })
            .map(|k| format!("mcp__gex__{k}"))
            .collect::<Vec<_>>()
            .join(",");
        cmd.args(["-e", "builtin:mcp", "--tools", &names]);
        Self::listen(root, dispatch)
    }
    pub(crate) fn listen(root: &Path, dispatch: &'a mut Handler<'a>) -> Result<Self> {
        let socket = UnixListener::bind(root.join("scope")).map_err(|_| BAD)?;
        socket.set_nonblocking(true).map_err(|_| BAD)?;
        Ok(Self {
            socket,
            peer: None,
            dispatch,
        })
    }
    pub(super) fn exchange(
        &mut self,
        batch: &mut batch::Batch,
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> Result<()> {
        while batch.outstanding() {
            let call = match batch.pending.take() {
                Some(call) => call,
                None => self.receive(cancel, deadline)?,
            };
            // Simultaneous reads may reach the serialized socket in reverse
            // order. Wait for the corresponding Pi start before dispatch.
            let Some(id) = batch.identify(&call)? else {
                batch.pending = Some(call);
                break;
            };
            let answer = self.respond(&call)?;
            batch.bind(id, sha256(answer.to_string().as_bytes()))?;
        }
        Ok(())
    }

    #[cfg(feature = "pi-runtime")]
    pub(crate) fn deliver(
        &mut self,
        name: &str,
        args: &Value,
        cancel: &AtomicBool,
        deadline: Instant,
    ) -> Result<(Value, Value)> {
        if !TOOLS.contains(&name) {
            return Err(BAD);
        }
        let call = self.receive(cancel, deadline)?;
        if call["name"] != name || call["args"] != *args {
            return Err(BAD);
        }
        let answer = self.respond(&call)?;
        Ok((call["request"].clone(), answer))
    }

    fn receive(&mut self, cancel: &AtomicBool, deadline: Instant) -> Result<Value> {
        let until = deadline.min(Instant::now() + Duration::from_secs(3));
        while self.peer.is_none() {
            if cancel.load(Ordering::Relaxed) {
                return Err("INTERRUPTED");
            }
            if Instant::now() >= until {
                return Err("PI_TOOL_TIMEOUT");
            }
            match self.socket.accept() {
                Ok((conn, _)) => {
                    let t = Some(Duration::from_secs(2));
                    conn.set_read_timeout(t).map_err(|_| BAD)?;
                    conn.set_write_timeout(t).map_err(|_| BAD)?;
                    self.peer = Some(BufReader::new(conn));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(3))
                }
                Err(_) => return Err(BAD),
            }
        }
        let conn = self.peer.as_mut().ok_or(BAD)?;
        let mut buf = vec![];
        conn.take(524288)
            .read_until(b'\n', &mut buf)
            .map_err(|_| BAD)?;
        if buf.last() != Some(&b'\n') {
            return Err(BAD);
        }
        let call = decode(&buf)?;
        if call["request"].is_null() {
            return Err(BAD);
        }
        Ok(call)
    }

    fn respond(&mut self, call: &Value) -> Result<Value> {
        let conn = self.peer.as_mut().ok_or(BAD)?;
        let name = call["name"].as_str().ok_or(BAD)?;
        let answer = (self.dispatch)(&call["request"], name, &call["args"])?;
        let wire = answer.to_string();
        writeln!(conn.get_mut(), "{wire}").map_err(|_| BAD)?;
        Ok(answer)
    }
}
