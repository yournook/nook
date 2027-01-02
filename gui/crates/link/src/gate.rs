//! What a device may say to the daemon. Each line is parsed, checked, and written again from what
//! was parsed, so the daemon reads what was checked and nothing else.

use std::io;

use nook_protocol::protocol::{
    ErrorCode, MAX_LINE_BYTES, PROTOCOL_VERSION, Request, Response, SessionInput,
};
use serde::Serialize;

use crate::PublicKey;

/// What comes next on the connection. The daemon can still be a step behind, such as when it refuses
/// to attach, but what may be sent here means nothing else to it then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    Requests,
    Subscriptions,
    Input,
    /// The daemon only talks from here on.
    Nothing,
}

pub(crate) struct Gate {
    device: PublicKey,
    active_tasks: u32,
    due: Due,
    line: Vec<u8>,
    is_too_long: bool,
}

#[derive(Debug)]
pub(crate) enum Step {
    /// A line for the daemon, with its end.
    Pass(Vec<u8>),
    /// A line for the device, with its end.
    Answer(Vec<u8>),
}

impl Gate {
    /// The daemon has to speak [`PROTOCOL_VERSION`], or what is parsed here would not be all that
    /// the device said.
    pub(crate) fn new(device: PublicKey, active_tasks: u32) -> Self {
        Self {
            device,
            active_tasks,
            due: Due::Requests,
            line: Vec::new(),
            is_too_long: false,
        }
    }

    /// Whether the device talks to an agent, or signs in to one, and can do nothing else here.
    pub(crate) fn is_in_conversation(&self) -> bool {
        self.due == Due::Input
    }

    /// An error ends the connection.
    pub(crate) fn take(
        &mut self,
        mut bytes: &[u8],
        mut act: impl FnMut(Step) -> io::Result<()>,
    ) -> io::Result<()> {
        while !bytes.is_empty() {
            let end = bytes.iter().position(|it| *it == b'\n');
            let part = &bytes[..end.unwrap_or(bytes.len())];
            if self.line.len() + part.len() > MAX_LINE_BYTES {
                self.is_too_long = true;
                self.line = Vec::new();
            }
            if !self.is_too_long {
                self.line.extend_from_slice(part);
            }
            let Some(end) = end else {
                return Ok(());
            };
            bytes = &bytes[end + 1..];
            let line = std::mem::take(&mut self.line);
            let step = if std::mem::take(&mut self.is_too_long) {
                self.too_long()?
            } else {
                self.check(&line)?
            };
            step.map_or(Ok(()), &mut act)?;
        }
        Ok(())
    }

    fn too_long(&self) -> io::Result<Option<Step>> {
        match self.due {
            Due::Requests => Ok(Some(Step::Answer(line_of(&Response::line_too_long())?))),
            Due::Subscriptions | Due::Input | Due::Nothing => Err(not_due()),
        }
    }

    fn check(&mut self, line: &[u8]) -> io::Result<Option<Step>> {
        match self.due {
            Due::Nothing => return Err(not_due()),
            Due::Input => {
                let input: SessionInput = serde_json::from_slice(line)?;
                return pass(&input).map(Some);
            }
            Due::Requests | Due::Subscriptions => {}
        }
        let mut request: Request = serde_json::from_slice(line)?;
        let is_about_subscriptions = matches!(
            request,
            Request::Subscribe { .. } | Request::Unsubscribe { .. }
        );
        if self.due == Due::Subscriptions && !is_about_subscriptions {
            return Err(not_due());
        }
        // An idle daemon stops for a client that says it is newer.
        if let Request::Hello { protocol } = request
            && protocol > PROTOCOL_VERSION
        {
            let code = ErrorCode::VersionMismatch {
                daemon_protocol: PROTOCOL_VERSION,
                client_protocol: protocol,
                active_tasks: self.active_tasks,
            };
            let why = format!(
                "the daemon speaks protocol {PROTOCOL_VERSION}, but the client speaks protocol \
                 {protocol}"
            );
            return answer(&Response::error(code, why)).map(Some);
        }
        if is_for_the_computer(&request) {
            let why = "only nook on the computer itself does that";
            return answer(&Response::error(ErrorCode::RequestFailed, why)).map(Some);
        }
        if let Request::OpenTerminal { device, .. } = &mut request {
            *device = Some(self.device.to_string());
        }
        self.due = match request {
            Request::Subscribe { .. } => Due::Subscriptions,
            Request::Attach { .. }
            | Request::AttachLead { .. }
            | Request::AttachTerminal { .. }
            | Request::AddAccount { .. } => Due::Input,
            Request::WatchUsage | Request::WatchProjects => Due::Nothing,
            _ => self.due,
        };
        pass(&request).map(Some)
    }
}

/// Only the program of an agent says something about itself, and only the computer restarts its
/// daemon and removes a device.
fn is_for_the_computer(request: &Request) -> bool {
    matches!(
        request,
        Request::HearAgent { .. }
            | Request::RestartDaemon
            | Request::CloseTerminalsOfDevices { .. }
    )
}

/// What was written shorter than it is written here could become too long for the daemon.
fn pass(message: &impl Serialize) -> io::Result<Step> {
    let line = line_of(message)?;
    if line.len() > MAX_LINE_BYTES + 1 {
        return answer(&Response::line_too_long());
    }
    Ok(Step::Pass(line))
}

fn answer(response: &Response) -> io::Result<Step> {
    line_of(response).map(Step::Answer)
}

fn line_of(message: &impl Serialize) -> io::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;
    line.push(b'\n');
    Ok(line)
}

fn not_due() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
