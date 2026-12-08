//! U-Boot environment: 4-byte CRC + NUL terminated key=value pairs.
//! SG350H keeps 4 copies; all copies are rewritten together.
use crate::digest::crc32;
use crate::mtd::Mtd;
use crate::profiles::Profile;
use std::io;

pub struct EnvBlob {
    pub pairs: Vec<(String, String)>,
}

impl EnvBlob {
    /// Parse the primary env copy; fall back to the redundant copies.
    pub fn read(mtd: &Mtd, profile: &Profile) -> io::Result<Self> {
        let mut last = String::from("no env copy readable");
        for (start, len) in profile.env_regions {
            let raw = mtd.read(*start, *len as usize)?;
            if raw.len() < 8 {
                last = format!("0x{start:x}: too short");
                continue;
            }
            let (crc_field, body) = raw.split_at(4);
            let expect = u32::from_le_bytes([crc_field[0], crc_field[1], crc_field[2], crc_field[3]]);
            let tail = raw.len() - 4;
            let got = crc32(&raw[4..]);
            let _ = tail;
            let mut pairs = Vec::new();
            for chunk in body.split(|b| *b == 0) {
                if chunk.is_empty() {
                    continue;
                }
                if let Some((k, v)) = chunk.split_first() {
                    let key = String::from_utf8_lossy([*k].as_slice()).to_string();
                    let value = String::from_utf8_lossy(&v[..]).trim_end_matches('\0').to_string();
                    if !key.is_empty() {
                        pairs.push((key, value));
                    }
                }
            }
            if got == expect && !pairs.is_empty() {
                return Ok(Self { pairs });
            }
            last = format!("0x{start:x}: crc 0x{expect:08x} != computed 0x{got:08x}, {} pairs", pairs.len());
        }
        Err(io::Error::new(io::ErrorKind::InvalidData, last))
    }

    pub fn serialize(&self, size: usize) -> Vec<u8> {
        let mut body = Vec::with_capacity(size);
        for (k, v) in &self.pairs {
            body.extend_from_slice(k.as_bytes());
            body.push(b'=');
            body.extend_from_slice(v.as_bytes());
            body.push(0);
        }
        if body.len() > size - 4 {
            panic!("env overflow: {} bytes > {} available", body.len(), size - 4);
        }
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(&crc32(&body).to_le_bytes());
        out.extend_from_slice(&body);
        out.resize(size, 0xff);
        out
    }

    pub fn set(&mut self, key: &str, value: &str) {
        if let Some(slot) = self.pairs.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value.to_string();
        } else {
            self.pairs.push((key.to_string(), value.to_string()));
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}
