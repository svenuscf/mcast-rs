use uuid::Uuid;

pub const HEADER_LEN: usize = 40;
pub const STREAM_ID: u64 = 1;

#[derive(Debug, PartialEq, Eq)]
pub struct Header {
    pub run: Uuid,
    pub stream: u64,
    pub sequence: u64,
}

impl Header {
    pub fn encode(&self, payload: &mut [u8]) {
        assert!(payload.len() >= HEADER_LEN);
        payload[..4].copy_from_slice(b"MCST");
        payload[4] = 1;
        payload[5] = 0;
        payload[6..8].copy_from_slice(&(HEADER_LEN as u16).to_be_bytes());
        payload[8..24].copy_from_slice(self.run.as_bytes());
        payload[24..32].copy_from_slice(&self.stream.to_be_bytes());
        payload[32..40].copy_from_slice(&self.sequence.to_be_bytes());
    }

    pub fn decode(payload: &[u8]) -> Option<Self> {
        if payload.len() < HEADER_LEN
            || &payload[..4] != b"MCST"
            || payload[4] != 1
            || payload[5] != 0
            || u16::from_be_bytes(payload[6..8].try_into().ok()?) as usize != HEADER_LEN
        {
            return None;
        }
        Some(Self {
            run: Uuid::from_bytes(payload[8..24].try_into().ok()?),
            stream: u64::from_be_bytes(payload[24..32].try_into().ok()?),
            sequence: u64::from_be_bytes(payload[32..40].try_into().ok()?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_round_trip_and_malformed_headers() {
        let h = Header {
            run: Uuid::from_u128(42),
            stream: 7,
            sequence: u64::MAX,
        };
        let mut bytes = [0; 64];
        h.encode(&mut bytes);
        assert_eq!(Header::decode(&bytes), Some(h));
        for len in 0..HEADER_LEN {
            assert!(Header::decode(&bytes[..len]).is_none());
        }
        for offset in [0, 4, 5, 6, 7] {
            let mut bad = bytes;
            bad[offset] ^= 1;
            assert!(Header::decode(&bad).is_none());
        }
    }
}
