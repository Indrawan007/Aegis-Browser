use std::io::{self, Read, Write};

use serde::{Serialize, de::DeserializeOwned};

use crate::codec::{MAX_FRAME_BYTES, encode_frame};
use crate::message::IpcError;

/// One end of a connection to another process.
///
/// Each message is a control frame followed by a payload: raw bytes such as a
/// response body, which would not fit into a frame. The other process can send
/// anything, so the receiver limits both, and only takes memory for bytes that
/// arrived.
#[derive(Debug)]
pub struct Channel<R, W> {
    reader: R,
    writer: W,
}

impl<R: Read, W: Write> Channel<R, W> {
    #[must_use]
    pub const fn new(reader: R, writer: W) -> Self {
        Self { reader, writer }
    }

    /// After [`IpcError::FrameTooLarge`], nothing was sent and the channel can
    /// still be used. Other errors end it.
    pub fn send<T: Serialize>(&mut self, message: &T, payload: &[u8]) -> Result<(), IpcError> {
        let frame = encode_frame(message)?;
        self.writer.write_all(&frame)?;
        self.writer
            .write_all(&(payload.len() as u64).to_be_bytes())?;
        self.writer.write_all(payload)?;
        self.writer.flush()?;
        Ok(())
    }

    /// Wait for a message. `max_payload` tells how many bytes may follow it.
    pub fn receive<T: DeserializeOwned>(
        &mut self,
        max_payload: impl FnOnce(&T) -> u64,
    ) -> Result<(T, Vec<u8>), IpcError> {
        let mut length = [0; 4];
        self.reader.read_exact(&mut length)?;
        let length = u32::from_be_bytes(length) as usize;
        if length > MAX_FRAME_BYTES {
            return Err(IpcError::FrameTooLarge {
                actual: length,
                max: MAX_FRAME_BYTES,
            });
        }
        let message = postcard::from_bytes(&self.read_bytes(length as u64)?)?;

        let mut length = [0; 8];
        self.reader.read_exact(&mut length)?;
        let length = u64::from_be_bytes(length);
        let max = max_payload(&message);
        if length > max {
            return Err(IpcError::PayloadTooLarge {
                actual: length,
                max,
            });
        }
        let payload = self.read_bytes(length)?;
        Ok((message, payload))
    }

    fn read_bytes(&mut self, length: u64) -> Result<Vec<u8>, IpcError> {
        let mut bytes = Vec::new();
        (&mut self.reader).take(length).read_to_end(&mut bytes)?;
        if (bytes.len() as u64) < length {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receive(bytes: &[u8], max: u64) -> Result<(String, Vec<u8>), IpcError> {
        Channel::new(bytes, io::sink()).receive(|_| max)
    }

    #[test]
    fn messages_arrive_with_their_payloads() {
        let mut sent = Vec::new();
        let mut sender = Channel::new(io::empty(), &mut sent);
        sender.send(&"one".to_owned(), b"payload").unwrap();
        // This one is not sent at all.
        assert!(matches!(
            sender.send(&"x".repeat(MAX_FRAME_BYTES), b"payload"),
            Err(IpcError::FrameTooLarge { .. })
        ));
        sender.send(&"two".to_owned(), b"").unwrap();

        let mut receiver = Channel::new(&sent[..], io::sink());
        let limit = |message: &String| if message == "one" { 7 } else { 0 };
        assert_eq!(
            receiver.receive(limit).unwrap(),
            ("one".to_owned(), b"payload".to_vec())
        );
        assert_eq!(
            receiver.receive(limit).unwrap(),
            ("two".to_owned(), Vec::new())
        );
        assert!(matches!(receiver.receive(limit), Err(IpcError::Closed(_))));
    }

    #[test]
    fn bad_input_is_rejected() {
        let mut sent = Vec::new();
        Channel::new(io::empty(), &mut sent)
            .send(&"one".to_owned(), b"payload")
            .unwrap();
        assert!(receive(&sent, 7).is_ok());
        assert!(matches!(
            receive(&sent, 6),
            Err(IpcError::PayloadTooLarge { actual: 7, max: 6 })
        ));
        for length in 0..sent.len() {
            assert!(matches!(
                receive(&sent[..length], 7),
                Err(IpcError::Closed(_))
            ));
        }
        assert!(matches!(
            receive(&[0xff; 20], 7),
            Err(IpcError::FrameTooLarge { .. })
        ));
        // A string that claims to be longer than its frame.
        assert!(matches!(
            receive(&[0, 0, 0, 1, 9, 0, 0, 0, 0, 0, 0, 0, 0], 7),
            Err(IpcError::Codec(_))
        ));
        // A huge payload that never comes takes no memory.
        let mut endless = sent[..sent.len() - 15].to_vec();
        endless.extend(u64::MAX.to_be_bytes());
        assert!(matches!(
            receive(&endless, u64::MAX),
            Err(IpcError::Closed(_))
        ));
    }
}
