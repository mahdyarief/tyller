//! The thread that reads the stream.

use std::io::{self, Read};
use std::sync::mpsc;

use super::{frame_error, PtyEvent, Shared};
use crate::frame::{read_frame, MAX_FRAME};
use crate::handshake::Hello;
use crate::message::{decode, Envelope};

/// Reads the agent's `Hello`, hands it over, then routes every reply to its
/// waiter until the stream ends.
pub(super) fn read_loop(
    mut reader: impl Read,
    shared: &Shared,
    hello: mpsc::Sender<io::Result<Hello>>,
) {
    let next = |reader: &mut dyn Read| -> io::Result<Option<Envelope>> {
        match read_frame(&mut &mut *reader, MAX_FRAME).map_err(frame_error)? {
            Some(body) => decode(&body)
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
            None => Ok(None),
        }
    };
    match next(&mut reader) {
        Ok(Some(Envelope::Hello(theirs))) => {
            let _ = hello.send(Ok(theirs));
        }
        Ok(Some(other)) => {
            let why = format!("the agent did not start with Hello: {other:?}");
            shared.close(why.clone());
            let _ = hello.send(Err(io::Error::new(io::ErrorKind::InvalidData, why)));
            return;
        }
        Ok(None) => {
            shared.close("the agent closed the stream before its Hello".into());
            return;
        }
        Err(error) => {
            shared.close(error.to_string());
            let _ = hello.send(Err(error));
            return;
        }
    }
    drop(hello);
    loop {
        match next(&mut reader) {
            Ok(Some(Envelope::Response { id, result })) => {
                // Absent when the caller gave up (deadline); dropped then.
                if let Some(waiter) = shared.calls.lock().unwrap().remove(&id) {
                    let _ = waiter.send(result);
                }
            }
            Ok(Some(Envelope::Pong { nonce })) => {
                if let Some(waiter) = shared.pings.lock().unwrap().remove(&nonce) {
                    let _ = waiter.send(());
                }
            }
            Ok(Some(Envelope::Changed { paths })) => {
                let callback = shared.on_changed.lock().unwrap().clone();
                if let Some(callback) = callback {
                    callback(paths);
                }
            }
            Ok(Some(Envelope::PtyData { id, bytes, .. })) => {
                shared.ptys.lock().unwrap().data(id, bytes);
            }
            Ok(Some(Envelope::PtyExit { id, code, reason })) => {
                let exit = PtyEvent::Exit { code, reason };
                shared.ptys.lock().unwrap().exit(id, exit);
            }
            Ok(Some(other)) => {
                shared.close(format!("unexpected message from the agent: {other:?}"));
                return;
            }
            Ok(None) => {
                shared.close("the agent closed the stream".into());
                return;
            }
            Err(error) => {
                shared.close(error.to_string());
                return;
            }
        }
    }
}
