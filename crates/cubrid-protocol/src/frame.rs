//! Size bounds for CAS response frames, shared by the sync and async transports.
//!
//! A response is `[4-byte DATA_LENGTH][CAS_INFO (4 bytes) + DATA_LENGTH bytes]`.
//! DATA_LENGTH comes from the peer, so it is checked before any buffer is
//! sized from it.

use crate::constants::SIZE_CAS_INFO;
use crate::error::ProtocolError;

/// Largest DATA_LENGTH accepted from a CAS.
///
/// The CAS writes DATA_LENGTH as a signed 32-bit integer, so a larger value is
/// not one a real CAS can send. A tighter limit could reject a legitimate
/// result: a single VARCHAR or BIT VARYING value can be about 1 GiB.
pub const MAX_RESPONSE_LENGTH: u32 = i32::MAX as u32;

/// Largest buffer reserved up front for a response.
///
/// A frame larger than this grows as its bytes arrive, so a header that claims
/// a huge frame cannot make the client allocate that much before the peer has
/// sent it.
pub const FRAME_PREALLOC_LIMIT: usize = 1 << 20;

/// Validate a DATA_LENGTH read from the wire and return the number of bytes
/// that follow it (`CAS_INFO` + body).
pub fn checked_frame_len(data_len: u32) -> Result<usize, ProtocolError> {
    if data_len > MAX_RESPONSE_LENGTH {
        return Err(ProtocolError::InvalidPacket(format!(
            "CAS response length {data_len} exceeds the maximum of {MAX_RESPONSE_LENGTH}"
        )));
    }
    usize::try_from(data_len)
        .ok()
        .and_then(|n| n.checked_add(SIZE_CAS_INFO))
        .ok_or_else(|| {
            ProtocolError::InvalidPacket(format!(
                "CAS response length {data_len} does not fit this platform"
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_lengths_up_to_the_maximum() {
        assert_eq!(checked_frame_len(0).unwrap(), SIZE_CAS_INFO);
        assert_eq!(checked_frame_len(1).unwrap(), 1 + SIZE_CAS_INFO);
        assert_eq!(
            checked_frame_len(MAX_RESPONSE_LENGTH).unwrap(),
            MAX_RESPONSE_LENGTH as usize + SIZE_CAS_INFO
        );
    }

    #[test]
    fn rejects_lengths_above_the_maximum() {
        for len in [MAX_RESPONSE_LENGTH + 1, u32::MAX] {
            assert!(matches!(
                checked_frame_len(len),
                Err(ProtocolError::InvalidPacket(_))
            ));
        }
    }
}
