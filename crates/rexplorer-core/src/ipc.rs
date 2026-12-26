//! Conversation with `rexplorer-svc`: one JSON line per request, one per answer.
//!
//! The pipe only accepts administrators and `NT AUTHORITY\SYSTEM`, because the service acts on
//! `dwm.exe`, `LogonUI.exe` and `LockApp.exe`.

use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::thread;
use std::time::Duration;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Stream};
use interprocess::os::windows::local_socket::ListenerOptionsExt;
use interprocess::os::windows::security_descriptor::SecurityDescriptor;
use serde::{Deserialize, Serialize};
use widestring::u16cstr;

use crate::error::{CoreError, Result};

const PIPE_NAME: &str = "rexplorer-svc";
/// No message comes close to this size.
const MAX_MESSAGE: u64 = 16 * 1024;

/// System process the service can restyle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    /// Windows of every application, drawn by `dwm.exe`.
    Dwm,
    /// Sign-in screen, drawn by `LogonUI.exe`.
    Logon,
    /// Screen shown before it, with the clock and the picture, drawn by `LockApp.exe`.
    Lock,
}

impl Target {
    pub const ALL: [Self; 3] = [Self::Dwm, Self::Logon, Self::Lock];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Dwm => "dwm",
            Self::Logon => "logon",
            Self::Lock => "lock",
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Why the service gave a target back to Windows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BlockReason {
    /// The process crashed with our DLL inside.
    Crashed,
    /// The PC or the service stopped abruptly right after the DLL was loaded.
    Interrupted,
    /// The DLL does not know this version of Windows.
    UnsupportedWindows,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetStatus {
    pub target: Target,
    pub enabled: bool,
    /// Processes currently holding the DLL.
    pub processes: Vec<u32>,
    /// The service is still looking for the functions of this version of Windows, which takes an
    /// Internet connection the first time.
    pub searching: bool,
    /// Set while the target is left to Windows, until Windows or Rexplorer is updated, or until it
    /// is enabled again.
    pub blocked: Option<BlockReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Request {
    Status,
    Enable(Target),
    /// Also unloads the DLL.
    Disable(Target),
}

/// State of every target after the request, or what went wrong.
pub type Answer = std::result::Result<Vec<TargetStatus>, String>;

/// Sends `request` to the running service.
///
/// # Errors
/// Returns [`CoreError::Io`] when the service is not running or refuses this user.
pub fn ask(request: Request) -> Result<Answer> {
    let name = PIPE_NAME.to_ns_name::<GenericNamespaced>()?;
    let mut stream = Stream::connect(name)?;
    send(&mut stream, &request)?;
    receive(stream)
}

/// Turns `target` on, leaving a service that has just started the time to listen.
///
/// # Errors
/// Returns [`CoreError::Io`] when the service cannot be reached or refuses.
pub fn enable(target: Target) -> Result<()> {
    let mut attempts = 20;
    loop {
        attempts -= 1;
        match ask(Request::Enable(target)) {
            Ok(Ok(_)) => return Ok(()),
            Ok(Err(err)) => return Err(std::io::Error::other(err).into()),
            Err(err) if attempts == 0 => return Err(err),
            Err(_) => thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// Answers requests one after the other, for as long as the process lives.
///
/// # Errors
/// Returns [`CoreError::Io`] when the pipe cannot be created, for instance if it already exists.
pub fn serve(mut handle: impl FnMut(Request) -> Answer) -> Result<()> {
    // Full access for `NT AUTHORITY\SYSTEM` and administrators, nobody else, never from the
    // network.
    let access =
        SecurityDescriptor::deserialize(u16cstr!("D:P(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)"))?;
    let listener = ListenerOptions::new()
        .name(PIPE_NAME.to_ns_name::<GenericNamespaced>()?)
        .security_descriptor(access)
        .create_sync()?;
    for stream in listener.incoming() {
        let served = stream.map_err(CoreError::from).and_then(|mut stream| {
            let request = receive(&stream)?;
            send(&mut stream, &handle(request))
        });
        if let Err(err) = served {
            tracing::warn!(%err, "Request dropped");
        }
    }
    Ok(())
}

fn send(mut stream: impl Write, message: &impl Serialize) -> Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    Ok(())
}

fn receive<T: for<'a> Deserialize<'a>>(stream: impl Read) -> Result<T> {
    let mut line = String::new();
    BufReader::new(stream.take(MAX_MESSAGE)).read_line(&mut line)?;
    Ok(serde_json::from_str(&line)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_trip() {
        let answer: Answer = Ok(vec![TargetStatus {
            target: Target::Dwm,
            enabled: true,
            processes: vec![42],
            searching: false,
            blocked: Some(BlockReason::Failed("two\nlines".to_owned())),
        }]);
        let mut wire = Vec::new();
        send(&mut wire, &answer).unwrap();
        assert_eq!(
            wire.iter().position(|&byte| byte == b'\n'),
            Some(wire.len() - 1)
        );
        assert_eq!(receive::<Answer>(&*wire).unwrap(), answer);

        let mut wire = Vec::new();
        send(&mut wire, &Request::Disable(Target::Logon)).unwrap();
        assert_eq!(
            receive::<Request>(&*wire).unwrap(),
            Request::Disable(Target::Logon)
        );
    }

    #[test]
    fn only_administrators_are_heard() {
        thread::spawn(|| serve(|_| Ok(Vec::new())));
        thread::sleep(Duration::from_millis(300));
        let elevated = crate::admin::is_elevated().unwrap();
        assert_eq!(ask(Request::Status).is_ok(), elevated);
    }
}
