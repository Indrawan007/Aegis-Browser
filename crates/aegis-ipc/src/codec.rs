use serde::{Serialize, de::DeserializeOwned};

use crate::message::IpcError;

/// Hard upper bound for a single control message.
///
/// Large payloads (frames, tiles, response bodies) must use shared memory or
/// chunked transfer instead of raising this bound.
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

const LENGTH_PREFIX_BYTES: usize = 4;

/// Encode a message as a big-endian length-prefixed frame.
pub fn encode_frame<T: Serialize>(value: &T) -> Result<Vec<u8>, IpcError> {
    let payload = postcard::to_allocvec(value)?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge {
            actual: payload.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    let length = u32::try_from(payload.len()).map_err(|_| IpcError::FrameTooLarge {
        actual: payload.len(),
        max: MAX_FRAME_BYTES,
    })?;

    let mut frame = Vec::with_capacity(LENGTH_PREFIX_BYTES + payload.len());
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

/// Encode data for the payload of a [`crate::Channel`], which has no fixed limit.
pub fn encode_payload<T: Serialize>(value: &T) -> Result<Vec<u8>, IpcError> {
    Ok(postcard::to_allocvec(value)?)
}

/// Read what [`encode_payload`] returned.
pub fn decode_payload<T: DeserializeOwned>(payload: &[u8]) -> Result<T, IpcError> {
    Ok(postcard::from_bytes(payload)?)
}

/// Validate and decode a length-prefixed frame.
///
/// The declared length is checked against [`MAX_FRAME_BYTES`] before the
/// payload slice is passed to the codec.
pub fn decode_frame<T: DeserializeOwned>(frame: &[u8]) -> Result<T, IpcError> {
    let (_, payload) = split_frame(frame)?;
    Ok(postcard::from_bytes(payload)?)
}

/// Validate a frame envelope without decoding its payload.
pub fn validate_frame_envelope(frame: &[u8]) -> Result<usize, IpcError> {
    let (length, _) = split_frame(frame)?;
    Ok(length)
}

fn split_frame(frame: &[u8]) -> Result<(usize, &[u8]), IpcError> {
    if frame.len() < LENGTH_PREFIX_BYTES {
        return Err(IpcError::Truncated);
    }
    let length = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge {
            actual: length,
            max: MAX_FRAME_BYTES,
        });
    }
    if frame.len() != LENGTH_PREFIX_BYTES + length {
        return Err(IpcError::InvalidLength {
            declared: length,
            actual: frame.len() - LENGTH_PREFIX_BYTES,
        });
    }
    Ok((length, &frame[LENGTH_PREFIX_BYTES..]))
}

#[cfg(test)]
mod tests {
    use aegis_core::{FrameId, RendererId, SiteInstanceId};

    use super::*;
    use crate::message::{
        ConsoleLevel, ConsoleMessage, PROTOCOL_VERSION, PermissionRequest, PermissionType,
        ProcessKind, ProtocolHello, RendererToBrowser,
    };

    #[test]
    fn control_message_roundtrips() {
        let message = RendererToBrowser::RequestPermission(PermissionRequest {
            frame_id: FrameId::new(3),
            permission: PermissionType::Notifications,
            user_gesture: true,
        });

        let frame = encode_frame(&message).expect("encode");
        let decoded: RendererToBrowser = decode_frame(&frame).expect("decode");

        assert_eq!(decoded, message);
        assert_eq!(
            validate_frame_envelope(&frame).expect("valid envelope"),
            frame.len() - LENGTH_PREFIX_BYTES
        );
    }

    #[test]
    fn oversized_declared_length_is_rejected_before_decoding() {
        let frame = [0xFF, 0xFF, 0xFF, 0xFF];

        assert!(matches!(
            decode_frame::<RendererToBrowser>(&frame),
            Err(IpcError::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn truncated_and_mismatched_frames_are_rejected() {
        assert!(matches!(
            decode_frame::<RendererToBrowser>(&[0, 1]),
            Err(IpcError::Truncated)
        ));

        let frame = [0, 0, 0, 4, 1, 2];
        assert!(matches!(
            decode_frame::<RendererToBrowser>(&frame),
            Err(IpcError::InvalidLength {
                declared: 4,
                actual: 2
            })
        ));
    }

    #[test]
    fn encoding_rejects_payload_above_bound() {
        let message = RendererToBrowser::ConsoleMessage(ConsoleMessage {
            level: ConsoleLevel::Log,
            text: "a".repeat(MAX_FRAME_BYTES),
        });

        assert!(matches!(
            encode_frame(&message),
            Err(IpcError::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn hello_reports_compatibility_and_identity() {
        let hello = ProtocolHello {
            version: PROTOCOL_VERSION,
            process: ProcessKind::Renderer,
            renderer_id: Some(RendererId::new(1)),
            site_instance: Some(SiteInstanceId::new(2)),
        };

        assert!(hello.is_compatible());
        assert!(hello.validate().is_ok());
        let bad = ProtocolHello {
            version: PROTOCOL_VERSION + 1,
            ..hello
        };
        assert!(!bad.is_compatible());
        assert!(bad.validate().is_err());
    }
}
