//! Pigweed HDLC UI-frame encoder and streaming decoder.

pub const FLAG: u8 = 0x7E;
pub const ESCAPE: u8 = 0x7D;
pub const UI_CONTROL: u8 = 0x03;

pub const RPC_ADDRESS: u64 = b'R' as u64; // 0x52 ('R')
pub const LOG_ADDRESS: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HdlcFrame {
    pub address: u64,
    pub control: u8,
    pub data: Vec<u8>,
}

fn encode_address(mut address: u64, out: &mut Vec<u8>) {
    loop {
        out.push(((address & 0x7F) as u8) << 1);
        address >>= 7;
        if address == 0 {
            break;
        }
    }
    if let Some(last) = out.last_mut() {
        *last |= 0x01;
    }
}

fn decode_address(raw: &[u8]) -> Option<(u64, usize)> {
    let mut addr: u64 = 0;
    for (i, &b) in raw.iter().enumerate() {
        if i >= 10 {
            return None;
        }
        addr |= ((b >> 1) as u64) << (i * 7);
        if (b & 0x01) != 0 {
            return Some((addr, i + 1));
        }
    }
    None
}

/// Encodes a Pigweed HDLC UI frame with IEEE CRC-32 FCS.
pub fn encode_ui_frame(address: u64, payload: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(payload.len() + 10);
    encode_address(address, &mut raw);
    raw.push(UI_CONTROL);
    raw.extend_from_slice(payload);
    let fcs = crc32fast::hash(&raw);
    raw.extend_from_slice(&fcs.to_le_bytes());

    let mut escaped = Vec::with_capacity(raw.len() + 8);
    escaped.push(FLAG);
    for b in raw {
        if b == FLAG || b == ESCAPE {
            escaped.push(ESCAPE);
            escaped.push(b ^ 0x20);
        } else {
            escaped.push(b);
        }
    }
    escaped.push(FLAG);
    escaped
}

#[derive(Default)]
pub struct HdlcDecoder {
    in_frame: bool,
    escaped: bool,
    buf: Vec<u8>,
}

impl HdlcDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8], out: &mut Vec<HdlcFrame>) {
        for &b in bytes {
            if b == FLAG {
                if self.in_frame && !self.buf.is_empty() && !self.escaped {
                    if let Some(frame) = Self::parse_frame(&self.buf) {
                        out.push(frame);
                    }
                }
                self.buf.clear();
                self.escaped = false;
                self.in_frame = true;
                continue;
            }
            if !self.in_frame {
                continue;
            }
            if self.escaped {
                self.buf.push(b ^ 0x20);
                self.escaped = false;
            } else if b == ESCAPE {
                self.escaped = true;
            } else {
                self.buf.push(b);
                if self.buf.len() > 8192 {
                    self.buf.clear();
                    self.in_frame = false;
                }
            }
        }
    }

    fn parse_frame(raw: &[u8]) -> Option<HdlcFrame> {
        if raw.len() < 6 {
            return None;
        }
        let fcs_offset = raw.len() - 4;
        let expected_fcs = u32::from_le_bytes([
            raw[fcs_offset],
            raw[fcs_offset + 1],
            raw[fcs_offset + 2],
            raw[fcs_offset + 3],
        ]);
        let body = &raw[..fcs_offset];
        if crc32fast::hash(body) != expected_fcs {
            return None;
        }
        let (address, addr_len) = decode_address(body)?;
        if body.len() < addr_len + 1 {
            return None;
        }
        let control = body[addr_len];
        let data = body[addr_len + 1..].to_vec();
        Some(HdlcFrame {
            address,
            control,
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_special_bytes() {
        let payload = vec![0x00, 0x7E, 0x7D, 0x5E, 0x5D, 0xFF, 0x42];
        let wire = encode_ui_frame(RPC_ADDRESS, &payload);
        let mut dec = HdlcDecoder::new();
        let mut frames = Vec::new();
        dec.push(&wire, &mut frames);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].address, RPC_ADDRESS);
        assert_eq!(frames[0].control, UI_CONTROL);
        assert_eq!(frames[0].data, payload);
    }
}
