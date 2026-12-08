//! MTD geometry, erase, write + readback verify. Zero external crates beyond libc.
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;

pub const MTD_CAP_PPLAIN_WRITE: u32 = 0x400;
pub const MTD_NO_ERASE: u32 = 0x1000;
pub const MTD_POWERUP_LOCK: u32 = 0x2000;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MtdInfo {
    pub size: u64,
    pub eraserazebit: i32,
    pub eraseraze: i32,
    pub writesize: i32,
    pub oobsize: i32,
    pub pad: u32,
    pub pid: i32,
    pub lg_ppb: u16,
    pub bitflip: u16,
    pub pad2: [u32; 2],
    pub writectr: i32,
    pub pad3: i32,
    pub corrected: u32,
    pub unfixed: u32,
    pub tail: [u8; 64],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct EraseReq {
    start: u32,
    length: u32,
}

const fn ioc(dir: u64, nr: u64, size: usize) -> libc::Ioctl {
    ((dir << 30) | ((b'M' as u64) << 8) | nr | ((size as u64) << 16)) as libc::Ioctl
}

const MEMGETINFO: libc::Ioctl = ioc(2, 1, std::mem::size_of::<MtdInfo>());
const MEMERASE: libc::Ioctl = ioc(1, 2, std::mem::size_of::<EraseReq>());
const MEMGETBADBLOCK: libc::Ioctl = ioc(1, 11, 8);

/// Probe which struct size the running kernel accepts for MEMGETINFO.
/// The ioctl number embeds the size, so only the exact kernel size succeeds;
/// everything else comes back as ENOTTY (errno 25).
pub fn probe_memgetinfo(index: u32) -> io::Result<(usize, Vec<u8>)> {
    let raw = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/mtd{index}"))?;
    let candidates: [usize; 14] = [40, 44, 48, 52, 56, 60, 64, 68, 72, 80, 88, 96, 104, 112];
    for size in candidates {
        let mut buf = vec![0u8; 128];
        let cmd = ioc(2, 1, size);
        let rc = unsafe { libc::ioctl(raw.as_raw_fd(), cmd, buf.as_mut_ptr()) };
        if rc == 0 {
            return Ok((size, buf));
        }
        let e = io::Error::last_os_error();
        println!("  size {:>3} -> errno {:?}", size, e.raw_os_error());
    }
    Err(io::Error::new(io::ErrorKind::Unsupported, "no MEMGETINFO size accepted"))
}

impl Default for MtdInfo {
    fn default() -> Self {
        unsafe { core::mem::zeroed() }
    }
}

#[derive(Debug, Clone)]
pub struct Partition {
    pub index: u32,
    pub name: String,
    pub size: u64,
    pub erase_size: u64,
    pub offset: Option<u64>,
}

/// Parse `/proc/mtd` and read `/sys/class/mtd/mtdN/offset` + `flags`.
pub fn discover() -> io::Result<Vec<Partition>> {
    let text = std::fs::read_to_string("/proc/mtd")?;
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let Some((dev, rest)) = line.split_once(':') else { continue };
        let Some(index) = dev.trim().strip_prefix("mtd").and_then(|v| v.parse().ok()) else { continue };
        let mut it = rest.split_whitespace();
        let Some(size) = it.next().and_then(|v| u64::from_str_radix(v, 16).ok()) else { continue };
        let Some(erase_size) = it.next().and_then(|v| u64::from_str_radix(v, 16).ok()) else { continue };
        let name = it.collect::<Vec<_>>().join(" ").trim_matches('"').to_string();
        let offset = std::fs::read_to_string(format!("/sys/class/mtd/mtd{index}/offset"))
            .ok()
            .and_then(|v| {
                let v = v.trim().to_string();
                if let Some(h) = v.strip_prefix("0x") {
                    u64::from_str_radix(h, 16).ok()
                } else {
                    v.parse().ok()
                }
            });
        out.push(Partition { index, name, size, erase_size, offset });
    }
    out.sort_by_key(|p| p.index);
    Ok(out)
}

pub fn flags(index: u32) -> Option<u32> {
    let raw = std::fs::read_to_string(format!("/sys/class/mtd/mtd{index}/flags")).ok()?;
    let raw = raw.trim().trim_start_matches("0x");
    u32::from_str_radix(raw, 16).ok()
}

pub struct Mtd {
    pub partition: Partition,
    raw: File,
    block: File,
    pub info: MtdInfo,
}

impl Mtd {
    pub fn open(partition: Partition) -> io::Result<Self> {
        let raw = OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!("/dev/mtd{}", partition.index))?;
        let block = OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!("/dev/mtdblock{}", partition.index))?;
        let mut info = MtdInfo::default();
        let rc = unsafe { libc::ioctl(raw.as_raw_fd(), MEMGETINFO, &mut info as *mut MtdInfo) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { partition, raw, block, info })
    }

    pub fn erase_size(&self) -> usize {
        self.info.eraseraze as usize
    }

    pub fn is_bad(&self, offset: u64) -> bool {
        let mut off: u64 = offset;
        let rc = unsafe { libc::ioctl(self.raw.as_raw_fd(), MEMGETBADBLOCK, &mut off as *mut u64) };
        rc != 0
    }

    pub fn erase(&self, offset: u64, length: u64) -> io::Result<()> {
        let req = EraseReq { start: offset as u32, length: length as u32 };
        let rc = unsafe { libc::ioctl(self.raw.as_raw_fd(), MEMERASE, &req as *const EraseReq) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Write one eraseblock from `offset`, then read it back and compare.
    pub fn write_eraseblock_verified(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        let es = self.erase_size();
        assert_eq!(data.len(), es, "write buffer must be exactly one eraseblock");
        self.erase(offset, es as u64)?;
        let mut written = 0usize;
        while written < es {
            let n = self.block.write_at(&data[written..], offset + written as u64)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "pwrite returned 0"));
            }
            written += n;
        }
        let mut back = vec![0u8; es];
        let mut read = 0usize;
        while read < es {
            let n = self.block.read_at(&mut back[read..], offset + read as u64)?;
            if n == 0 {
                break;
            }
            read += n;
        }
        if back != data {
            let bad = back.iter().zip(data).filter(|(a, b)| a != b).count();
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("readback mismatch: {bad} bytes differ at 0x{offset:x}"),
            ));
        }
        Ok(())
    }

    /// Read a region through the block device.
    pub fn read(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let mut buf = vec![0u8; len];
        let mut done = 0usize;
        while done < len {
            let n = self.block.read_at(&mut buf[done..], offset + done as u64)?;
            if n == 0 {
                break;
            }
            done += n;
        }
        buf.truncate(done);
        Ok(buf)
    }
}
