//! Container for saved plugin settings: `MKP1`, checksum, then length-prefixed parts.
//!
//! The checksum matters: many plugins crash on damaged data, so it must be
//! caught before the plugin sees it.

const MAGIC: &[u8; 4] = b"MKP1";

fn checksum(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ *b as u64).wrapping_mul(0x100_0000_01b3))
}

pub fn pack(parts: &[&[u8]]) -> Vec<u8> {
    let mut body = Vec::new();
    for p in parts {
        body.extend((p.len() as u32).to_le_bytes());
        body.extend(*p);
    }
    let mut out = MAGIC.to_vec();
    out.extend(checksum(&body).to_le_bytes());
    out.extend(body);
    out
}

pub fn unpack(data: &[u8]) -> Result<Vec<&[u8]>, String> {
    let bad = || "the saved plugin settings are damaged".to_string();
    let rest = data.strip_prefix(MAGIC).ok_or_else(bad)?;
    let (sum, mut body) = rest.split_at_checked(8).ok_or_else(bad)?;
    if sum != checksum(body).to_le_bytes() {
        return Err(bad());
    }
    let mut parts = Vec::new();
    while !body.is_empty() {
        let (len, rest) = body.split_first_chunk::<4>().ok_or_else(bad)?;
        let (part, rest) = rest.split_at_checked(u32::from_le_bytes(*len) as usize).ok_or_else(bad)?;
        parts.push(part);
        body = rest;
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_damage() {
        let blob = pack(&[b"abc", b"", &[7; 300]]);
        assert_eq!(unpack(&blob).unwrap(), [b"abc".as_slice(), b"", &[7; 300]]);
        for i in 0..blob.len() {
            let mut b = blob.clone();
            b[i] ^= 0x10;
            assert!(unpack(&b).is_err());
            assert!(unpack(&blob[..i]).is_err());
        }
    }
}
