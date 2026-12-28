//! Conversation between the file manager and the search of `rexplorer-svc`: one JSON line per
//! search, one per answer.
//!
//! Unlike [`crate::ipc`], any user of this PC may ask, but only ever learns about files whose
//! folder they are allowed to open.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use interprocess::os::windows::named_pipe::{DuplexPipeStream, PipeListenerOptions, pipe_mode};
use interprocess::os::windows::security_descriptor::SecurityDescriptor;
use widestring::u16cstr;

use super::{Answer, Request};
use crate::error::{CoreError, Result};

const PIPE: &str = r"\\.\pipe\rexplorer-search";
const MAX_REQUEST: u64 = 64 * 1024;
const MAX_ANSWER: u64 = 8 * 1024 * 1024;
/// Windows searching at the same time.
const MAX_CLIENTS: usize = 32;

/// Open conversation with the service.
#[derive(Debug)]
pub struct Client(BufReader<File>);

impl Client {
    /// Fails at once when the service is not running.
    ///
    /// # Errors
    /// Returns [`CoreError::Io`] when nobody listens.
    pub fn connect() -> Result<Self> {
        // `FILE_GENERIC_READ | FILE_GENERIC_WRITE`, without the right to create a pipe of the same
        // name, which the service keeps for itself.
        const READ_AND_WRITE: u32 = 0x0012_019B;
        let pipe = OpenOptions::new()
            .access_mode(READ_AND_WRITE)
            .read(true)
            .write(true)
            .open(PIPE)?;
        Ok(Self(BufReader::new(pipe)))
    }

    /// Searches, and waits for the answer.
    ///
    /// # Errors
    /// Returns an error when the service stopped.
    pub fn ask(&mut self, request: &Request) -> Result<Answer> {
        write_line(self.0.get_mut(), request)?;
        read_line(&mut self.0, MAX_ANSWER)
    }
}

/// Tells whether the person asking may open a folder.
pub type Allowed<'a> = dyn FnMut(&Path) -> bool + 'a;

/// Answers searches for as long as the process lives. `search` must drop every result whose folder
/// is refused by the function it receives.
///
/// # Errors
/// Returns [`CoreError::Io`] when the pipe cannot be created, for instance if it already exists.
pub fn serve(
    search: impl Fn(&Request, &mut Allowed<'_>) -> Answer + Send + Sync + 'static,
) -> Result<()> {
    // Full access for `NT AUTHORITY\SYSTEM`, administrators and whoever created the pipe. Whoever is
    // signed in at this PC may talk, but not create the pipe. Nobody from the network.
    let access = SecurityDescriptor::deserialize(u16cstr!(
        "D:P(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;0x0012019b;;;IU)"
    ))?;
    let listener = PipeListenerOptions::new()
        .path(Path::new(PIPE))
        .security_descriptor(Some(access))
        .create_duplex::<pipe_mode::Bytes>()?;
    let search = Arc::new(search);
    let clients = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(err) => {
                tracing::warn!(%err, "Search conversation refused");
                thread::sleep(Duration::from_secs(1));
                continue;
            }
        };
        if clients.fetch_add(1, Ordering::Relaxed) >= MAX_CLIENTS {
            clients.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let (search, clients) = (Arc::clone(&search), Arc::clone(&clients));
        thread::spawn(move || {
            if let Err(err) = converse(&stream, &*search) {
                tracing::debug!(%err, "Search conversation over");
            }
            clients.fetch_sub(1, Ordering::Relaxed);
        });
    }
    Ok(())
}

fn converse(
    stream: &DuplexPipeStream<pipe_mode::Bytes>,
    search: &impl Fn(&Request, &mut Allowed<'_>) -> Answer,
) -> Result<()> {
    let mut reader = BufReader::new(stream);
    loop {
        let request: Request = read_line(&mut reader, MAX_REQUEST)?;
        // Asked again for each search: rights may have changed.
        let mut known = HashMap::<PathBuf, bool>::new();
        let mut allowed = |folder: &Path| {
            if let Some(answer) = known.get(folder) {
                return *answer;
            }
            // Windows itself decides, by opening the folder in the name of the person asking.
            let answer = stream
                .impersonate_client()
                .is_ok_and(|_guard| std::fs::read_dir(folder).is_ok());
            known.insert(folder.to_path_buf(), answer);
            answer
        };
        let answer = search(&request, &mut allowed);
        write_line(&mut &*stream, &answer)?;
    }
}

fn write_line(stream: &mut impl Write, message: &impl serde::Serialize) -> Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    Ok(())
}

fn read_line<T: for<'a> serde::Deserialize<'a>>(
    reader: &mut impl BufRead,
    limit: u64,
) -> Result<T> {
    let mut line = Vec::new();
    reader.take(limit).read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(CoreError::Io(std::io::ErrorKind::UnexpectedEof.into()));
    }
    Ok(serde_json::from_slice(&line)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Hit;

    #[test]
    fn answers_only_what_the_caller_may_see() {
        thread::spawn(|| {
            serve(|request, allowed| {
                let hits = ["C:\\Windows", "C:\\System Volume Information"]
                    .into_iter()
                    .filter(|folder| allowed(Path::new(folder)))
                    .map(|folder| Hit {
                        path: Path::new(folder).join(&request.text),
                        is_dir: false,
                        rank: 0,
                    })
                    .collect();
                Answer {
                    hits,
                    ..Answer::default()
                }
            })
        });
        thread::sleep(Duration::from_millis(300));
        let mut client = Client::connect().expect("connect");
        let request = Request {
            text: "été.txt".to_owned(),
            folder: None,
            hidden: false,
            limit: 10,
        };
        // The same conversation serves several searches.
        for _ in 0..2 {
            let answer = client.ask(&request).expect("answer");
            assert_eq!(answer.hits[0].path, Path::new("C:\\Windows\\été.txt"));
            assert_eq!(answer.hits.len(), 1, "a protected folder was shown");
        }
    }
}
