//! omnid: one program for the admin's machine and for a server.
//!
//! So far it only shakes hands: `omnid stdio` answers on its own stdin and
//! stdout. Later this command will join them to the socket of a daemon in the
//! background, which keeps the sessions when the connection breaks.

use omni_proto::frame::CONTROL;
use omni_proto::{Action, Frame, Kind, Message, VERSION};
use std::io::{self, ErrorKind, Read, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let command = std::env::args().nth(1);
    match command.as_deref() {
        Some("stdio") => match serve(&mut io::stdin().lock(), &mut io::stdout().lock()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("omnid: {e}");
                ExitCode::FAILURE
            }
        },
        Some("--version") => {
            println!(
                "omnid {} (protocol {VERSION})",
                env!("CARGO_PKG_VERSION")
            );
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("usage: omnid stdio | --version");
            ExitCode::from(2)
        }
    }
}

/// Speaks with one client until it leaves.
fn serve(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    send(to, &Message::Hello { version: VERSION })?;
    match receive(from)? {
        None => return Ok(()),
        Some(Message::Hello { version: VERSION }) => {}
        Some(Message::Hello { version }) => {
            return Err(invalid(format!(
                "the client speaks protocol {version}, this is {VERSION}"
            )));
        }
        Some(_) => return Err(invalid("the client did not say hello")),
    }
    while let Some(message) = receive(from)? {
        let Message::Request { id, action } = message else {
            return Err(invalid("a client may only send requests"));
        };
        let error = match serde_json::from_value::<Action>(action) {
            Ok(_) => "not done yet".to_string(),
            Err(e) => format!("no such action: {e}"),
        };
        send(to, &Message::Failed { id, error })?;
    }
    Ok(())
}

fn send(to: &mut impl Write, message: &Message) -> io::Result<()> {
    message.to_frame()?.write(to)?;
    to.flush()
}

fn receive(from: &mut impl Read) -> io::Result<Option<Message>> {
    let Some(frame) = Frame::read(from)? else {
        return Ok(None);
    };
    if frame.kind != Kind::Message || frame.stream != CONTROL {
        return Err(invalid("there are no open streams"));
    }
    Ok(Some(Message::from_frame(&frame)?))
}

fn invalid(what: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn talk(messages: &[Message]) -> (io::Result<()>, Vec<Message>) {
        let mut input = vec![];
        for m in messages {
            send(&mut input, m).unwrap();
        }
        let mut output = vec![];
        let result = serve(&mut &input[..], &mut output);
        let mut from = &output[..];
        let mut answers = vec![];
        while let Some(m) = receive(&mut from).unwrap() {
            answers.push(m);
        }
        (result, answers)
    }

    const HELLO: Message = Message::Hello { version: VERSION };

    #[test]
    fn an_unknown_action_does_not_end_the_connection() {
        let unknown = Message::Request {
            id: 1,
            action: json!({"name": "moon.land"}),
        };
        let known = Message::request(2, &Action::SessionList).unwrap();
        let (result, answers) = talk(&[HELLO, unknown, known]);
        result.unwrap();
        assert_eq!(answers[0], HELLO);
        assert!(matches!(&answers[1], Message::Failed { id: 1, error } if error.contains("no such action")));
        assert!(matches!(&answers[2], Message::Failed { id: 2, .. }));
    }

    #[test]
    fn another_version_is_refused() {
        let (result, _) = talk(&[Message::Hello { version: VERSION + 1 }]);
        assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidData);
    }
}
