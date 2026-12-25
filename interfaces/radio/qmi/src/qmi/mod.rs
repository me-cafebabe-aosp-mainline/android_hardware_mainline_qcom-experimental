//
// SPDX-FileCopyrightText: The LineageOS Project
// SPDX-License-Identifier: Apache-2.0
//

//! Safe, bounds-checked QMI framing and TLV encoding/decoding.

pub mod dms;
pub mod ims;
pub mod nas;
pub mod uim;
pub mod voice;
pub mod wds;
pub mod wms;

use std::fmt;

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceId {
    Wds = 1,
    Dms = 2,
    Nas = 3,
    Wms = 5,
    Voice = 9,
    Uim = 11,
    Ims = 18,
    Wda = 26,
}

#[derive(Debug)]
pub enum QmiError {
    Transport(i32),
    Timeout,
    ServiceUnavailable(u32),
    QmiStatus(u16),
    Malformed(&'static str),
}

impl fmt::Display for QmiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "QRTR transport errno={e}"),
            Self::Timeout => write!(f, "QMI request timed out"),
            Self::ServiceUnavailable(s) => write!(f, "QMI service {s} not registered on QRTR"),
            Self::QmiStatus(code) => write!(f, "QMI error status 0x{code:04x}"),
            Self::Malformed(msg) => write!(f, "malformed QMI payload: {msg}"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct QmiHeader {
    pub flags: u8,
    pub txn_id: u16,
    pub msg_id: u16,
    pub tlv_len: u16,
}

impl QmiHeader {
    pub fn request(txn_id: u16, msg_id: u16, tlv_len: u16) -> Self {
        Self {
            flags: 0x00,
            txn_id,
            msg_id,
            tlv_len,
        }
    }

    pub fn to_bytes(self) -> [u8; 7] {
        let txn = self.txn_id.to_le_bytes();
        let msg = self.msg_id.to_le_bytes();
        let len = self.tlv_len.to_le_bytes();
        [self.flags, txn[0], txn[1], msg[0], msg[1], len[0], len[1]]
    }

    pub fn parse(buf: &[u8]) -> Result<Self, QmiError> {
        if buf.len() < 7 {
            return Err(QmiError::Malformed("packet shorter than 7-byte QMI header"));
        }
        Ok(Self {
            flags: buf[0],
            txn_id: u16::from_le_bytes([buf[1], buf[2]]),
            msg_id: u16::from_le_bytes([buf[3], buf[4]]),
            tlv_len: u16::from_le_bytes([buf[5], buf[6]]),
        })
    }
}

/// Safe QMI TLV builder.
#[derive(Default)]
pub struct TlvWriter {
    buf: Vec<u8>,
}

impl TlvWriter {
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    pub fn put_tlv(&mut self, tlv_type: u8, value: &[u8]) {
        self.buf.push(tlv_type);
        self.buf.extend_from_slice(&(value.len() as u16).to_le_bytes());
        self.buf.extend_from_slice(value);
    }

    pub fn put_u8(&mut self, tlv_type: u8, v: u8) {
        self.put_tlv(tlv_type, &[v]);
    }

    pub fn put_u16(&mut self, tlv_type: u8, v: u16) {
        self.put_tlv(tlv_type, &v.to_le_bytes());
    }

    pub fn put_u32(&mut self, tlv_type: u8, v: u32) {
        self.put_tlv(tlv_type, &v.to_le_bytes());
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.buf
    }
}

/// Bounds-checked QMI TLV reader over a full QMI message slice (`buf[7..]`).
pub struct TlvReader<'a> {
    tlvs: &'a [u8],
}

impl<'a> TlvReader<'a> {
    pub fn from_packet(pkt: &'a [u8]) -> Result<Self, QmiError> {
        if pkt.len() < 7 {
            return Err(QmiError::Malformed("short QMI packet"));
        }
        Ok(Self { tlvs: &pkt[7..] })
    }

    pub fn iter(&self) -> TlvIter<'a> {
        TlvIter { rem: self.tlvs }
    }

    pub fn find(&self, target: u8) -> Option<&'a [u8]> {
        self.iter().find(|(t, _)| *t == target).map(|(_, v)| v)
    }

    /// Validates mandatory QMI Result TLV (`0x02`).
    pub fn check_result(&self) -> Result<(), QmiError> {
        let v = self
            .find(0x02)
            .ok_or(QmiError::Malformed("missing result TLV 0x02"))?;
        if v.len() < 4 {
            return Err(QmiError::Malformed("short result TLV 0x02"));
        }
        let result = u16::from_le_bytes([v[0], v[1]]);
        let error = u16::from_le_bytes([v[2], v[3]]);
        if result == 0 {
            Ok(())
        } else {
            Err(QmiError::QmiStatus(error))
        }
    }
}

pub struct TlvIter<'a> {
    rem: &'a [u8],
}

impl<'a> Iterator for TlvIter<'a> {
    type Item = (u8, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        if self.rem.len() < 3 {
            return None;
        }
        let t = self.rem[0];
        let l = u16::from_le_bytes([self.rem[1], self.rem[2]]) as usize;
        if self.rem.len() < 3 + l {
            self.rem = &[];
            return None;
        }
        let v = &self.rem[3..3 + l];
        self.rem = &self.rem[3 + l..];
        Some((t, v))
    }
}

pub fn le_u16(b: &[u8]) -> Option<u16> {
    b.get(0..2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

pub fn le_u32(b: &[u8]) -> Option<u32> {
    b.get(0..4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

pub fn le_u64(b: &[u8]) -> Option<u64> {
    b.get(0..8).map(|s| {
        u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])
    })
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if b.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(b.len() / 2);
    for pair in b.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}
