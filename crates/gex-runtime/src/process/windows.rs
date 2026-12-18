//! Start suspended, join a Windows job, then resume. Dropping the job closes
//! inherited output pipes even if the CLI started another child.
use super::*;
use process_wrap::std::{CommandWrap, JobObject, KillOnDrop};
use std::{
    io::{Read, Write},
    thread,
};

pub(crate) fn invoke(
    cmd: &mut Command,
    payload: &[u8],
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    let ready = || {
        if cancel.load(Ordering::Relaxed) {
            Err("INTERRUPTED")
        } else if Instant::now() >= deadline {
            Err("RUNTIME_TIMEOUT")
        } else {
            Ok(())
        }
    };
    ready()?;
    let empty = Command::new(cmd.get_program());
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut command = CommandWrap::from(std::mem::replace(cmd, empty));
    let mut child = command
        .wrap(JobObject)
        .wrap(KillOnDrop)
        .spawn()
        .map_err(|_| BLOCKED)?;
    let mut input = child.stdin().take().ok_or(BLOCKED)?;
    let output = child.stdout().take().ok_or(BLOCKED)?;
    thread::scope(|scope| {
        let write = scope.spawn(move || input.write_all(payload));
        let read = scope.spawn(move || {
            let mut data = Vec::new();
            output
                .take(16 * 1024 * 1024 + 1)
                .read_to_end(&mut data)
                .map_err(|_| BLOCKED)?;
            check(data.len() <= 16 * 1024 * 1024)?;
            Ok::<_, &'static str>(data)
        });
        let result = (|| {
            loop {
                ready()?;
                if let Some(status) = child.try_wait().map_err(|_| BLOCKED)? {
                    check(status.success())?;
                    break;
                }
                thread::sleep(Duration::from_millis(4));
            }
            write.join().map_err(|_| BLOCKED)?.map_err(|_| BLOCKED)?;
            read.join().map_err(|_| BLOCKED)?
        })();
        if result.is_err() {
            let _ = child.start_kill();
        }
        // Release all job handles before joining readers on a timeout.
        drop(child);
        result
    })
}
