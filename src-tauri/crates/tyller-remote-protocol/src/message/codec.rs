//! Packs an `Envelope` and unpacks it.

use super::Envelope;

#[derive(Debug)]
pub enum CodecError {
    Encode(String),
    Decode(String),
}

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Encode(why) => write!(f, "cannot encode message: {why}"),
            Self::Decode(why) => write!(f, "cannot decode message: {why}"),
        }
    }
}

impl std::error::Error for CodecError {}

/// The body of one frame. Field names are kept (`to_vec_named`), so a message
/// stays readable in a dump and tolerant of an added optional field.
pub fn encode(envelope: &Envelope) -> Result<Vec<u8>, CodecError> {
    rmp_serde::to_vec_named(envelope).map_err(|e| CodecError::Encode(e.to_string()))
}

/// Never panics, whatever the bytes.
pub fn decode(body: &[u8]) -> Result<Envelope, CodecError> {
    rmp_serde::from_slice(body).map_err(|e| CodecError::Decode(e.to_string()))
}
