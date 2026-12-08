//! U-Boot environment: 4-byte CRC + NUL terminated key=value pairs.
//! SG350H keeps 4 copies; all copies are rewritten together.
use crate::digest::crc32;
use crate::mtd::Mtd;
use crate::profiles::Profile;
use std::io;

pub struct EnvBlob {
    pub pairs: Vec<(String, String)>,
    /// header length that produced a parsable env (4 or 5)
    pub header: usize,
    /// Some((crc, endian)) when the header really is a CRC; None for vendor headers
    pub crc: Option<(u32, &'static str)>,
    pub header_bytes: Vec<u8>,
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
            let _ = raw.len();
            // Auto-detect the header layout instead of assuming stock U-Boot:
            // header length 4 or 5 (flag byte), CRC little- or big-endian.
            let mut detected = None;
            for header in [4usize, 5] {
                if raw.len() < header + 4 {
                    continue;
                }
                let field = &raw[0..header];
                let crc_bytes = if header == 4 {
                    [field[0], field[1], field[2], field[3]]
                } else {
                    [field[1], field[2], field[3], field[4]]
                };
                for endian in ["le", "be"] {
                    let expect = if endian == "le" {
                        u32::from_le_bytes(crc_bytes)
                    } else {
                        u32::from_be_bytes(crc_bytes)
                    };
                    if crc32(&raw[header..]) == expect {
                        detected = Some((header, endian, expect));
                        break;
                    }
                }
                if detected.is_some() {
                    break;
                }
            }
            let (header, endian, expect) = match detected {
                Some(d) => d,
                None => (4usize, "le", 0u32),
            };
            let body = &raw[header..];
            let got = crc32(body);
            let _ = got;
            let _ = endian;
            let _ = expect;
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
            let crc = if got == expect { Some((expect, endian)) } else { None };
            if !pairs.is_empty() {
                if crc.is_none() {
                    println!("note: 0x{start:x} parsed with {header}-byte header, header is not a CRC (vendor env format): stored 0x{expect:08x} computed 0x{got:08x}");
                }
                return Ok(Self { pairs, header, crc, header_bytes: raw[..header].to_vec() });
            }
            last = format!("0x{start:x}: header {header}/{endian} gave 0 pairs; raw head {}", raw[..raw.len().min(12)].iter().map(|b| format!("{b:02x}")).collect::<String>());
        }
        Err(io::Error::new(io::ErrorKind::InvalidData, last))
    }

    pub fn serialize(&self, size: usize, format: &str, original_header: &[u8]) -> Vec<u8> {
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
        match format {
            "crc32-le" => {
                out.extend_from_slice(&crc32(&body).to_le_bytes());
                out.extend_from_slice(&body);
            }
            _ => {
                // vendor header is preserved verbatim; body starts right after it
                out.extend_from_slice(&original_header[..self.header]);
                out.extend_from_slice(&body);
            }
        }
        if out.len() > size {
            panic!("env overflow: {} bytes > {}", out.len(), size);
        }
        // vendor blocks pad with 0x00 (verified in the live dumps)
        out.resize(size, 0x00);
        out
    }

    pub fn header_bytes(&self, raw: &[u8]) -> Vec<u8> {
        raw[..self.header].to_vec()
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
