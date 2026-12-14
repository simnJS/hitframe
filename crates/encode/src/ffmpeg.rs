use std::{
    io::{self, Read},
    process::Command,
};

const STDERR_LIMIT: usize = 8 * 1024;

pub(crate) fn command() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    cmd
}

pub(crate) fn stderr_tail(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(STDERR_LIMIT)..])
        .trim()
        .to_owned()
}

pub(crate) fn read_stderr(mut reader: impl Read) -> io::Result<String> {
    let mut tail = Vec::with_capacity(STDERR_LIMIT);
    let mut buf = [0; 4096];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(stderr_tail(&tail));
        }
        let excess = (tail.len() + n).saturating_sub(STDERR_LIMIT);
        tail.drain(..excess);
        tail.extend_from_slice(&buf[..n]);
    }
}
