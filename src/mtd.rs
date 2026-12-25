//! MTD geometry, erase, write + readback verify. Zero external crates beyond libc.
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;

pub const MTD_CAP_PPLAIN_WRITE: u32 = 0x400;
pub const MTD_NO_ERASE: u32 = 0x1000;
pub const MTD_POWERUP_LOCK: u32 = 0x2000;


#[repr(C)]
#[derive(Clone, Copy, Default)]
struct EraseReq {
    start: u32,
    length: u32,
}

const fn ioc(dir: u64, nr: u64, size: usize) -> libc::Ioctl {
    ((dir << 30) | ((b'M' as u64) << 8) | nr | ((size as u64) << 16)) as libc::Ioctl
}

const MEMERASE: libc::Ioctl = ioc(1, 2, std::mem::size_of::<EraseReq>());
const MEMGETBADBLOCK: libc::Ioctl = ioc(1, 11, 8);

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
    /// Block node is optional: some vendor kernels reject O_RDWR on /dev/mtdblockN
    /// with EPERM while the char node is writable; then all I/O goes through `raw`.
    block: Option<File>,
    pub size: u64,
    pub erase_size: u64,
    pub write_size: u64,
    pub oob_size: u64,
}

pub fn sysfs_number(index: u32, field: &str) -> Option<u64> {
    let raw = std::fs::read_to_string(format!("/sys/class/mtd/mtd{index}/{field}")).ok()?;
    let raw = raw.trim().to_string();
    if let Some(hex) = raw.strip_prefix("0x") {
        u64::from_str_radix(hex, 16).ok()
    } else {
        raw.parse().ok()
    }
}

/// Classify a node: 'c' character, 'b' block, 'x' unknown/absent.
pub fn node_kind(path: &str) -> char {
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    let c = match std::ffi::CString::new(path) {
        Ok(c) => c,
        Err(_) => return 'x',
    };
    if unsafe { libc::stat(c.as_ptr(), st.as_mut_ptr()) } != 0 {
        return 'x';
    }
    let mode = unsafe { st.assume_init() }.st_mode as u32;
    if mode & 0o170000 == 0o020000 {
        'c'
    } else if mode & 0o170000 == 0o060000 {
        'b'
    } else {
        'x'
    }
}

/// Vendor rootfs put MTD char nodes in different places; find the character node.
pub fn find_char_node(index: u32) -> Option<String> {
    for cand in [
        format!("/dev/mtd{index}"),
        format!("/dev/mtd/character{index}"),
        format!("/dev/mtd{index}c"),
        format!("/dev/character{index}"),
    ] {
        if node_kind(&cand) == 'c' {
            return Some(cand);
        }
    }
    None
}

pub fn find_block_node(index: u32) -> Option<String> {
    for cand in [
        format!("/dev/mtdblock{index}"),
        format!("/dev/mtd/block{index}"),
        format!("/dev/block{index}"),
    ] {
        if node_kind(&cand) == 'b' {
            return Some(cand);
        }
    }
    None
}

impl Mtd {
    pub fn open(partition: Partition) -> io::Result<Self> {
        let index = partition.index;
        let char_path = find_char_node(index).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("no character node for mtd{index} (checked /dev/mtd{index}, /dev/mtd/character{index})"))
        })?;
        let block_path = find_block_node(index).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("no block node for mtd{index} (checked /dev/mtdblock{index}, /dev/mtd/block{index})"))
        })?;
        let raw = OpenOptions::new().read(true).write(true).open(&char_path).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("打开 {char_path}（mtd{index} {}）读写失败: {e}（flags=0x{:x}）", partition.name, flags(index).unwrap_or(0)),
            )
        })?;
        let block = match OpenOptions::new().read(true).write(true).open(&block_path) {
            Ok(f) => Some(f),
            // 回退：部分厂商内核 /dev/mtdblockN 拒绝 O_RDWR（EPERM），但字符设备可写，
            // 用字符设备做 pwrite/pread 即可（与 nandwrite 相同路径）。
            // Some vendor kernels expose /dev/mtdblockN but fail O_RDWR with
            // EPERM or ENXIO (no such device/address); the char node is authoritative.
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied
                || e.raw_os_error() == Some(libc::EPERM)
                || e.raw_os_error() == Some(libc::ENXIO) => None,
            Err(e) => {
                return Err(io::Error::new(e.kind(), format!("打开 {block_path}（mtd{index} {}）读写失败: {e}", partition.name)));
            }
        };
        let size = sysfs_number(index, "size").unwrap_or(partition.size);
        let erase_size = sysfs_number(index, "erasesize").unwrap_or(partition.erase_size);
        let write_size = sysfs_number(index, "writesize").unwrap_or(2048);
        let oob_size = sysfs_number(index, "oobsize").unwrap_or(64);
        Ok(Self { partition, raw, block, size, erase_size, write_size, oob_size })
    }

    pub fn block_fd(&self) -> &File {
        self.block.as_ref().unwrap_or(&self.raw)
    }

    /// Prefer block node reads; fall back to char node (mtdchar pread works).
    pub fn read_at_io(&self, buf: &mut [u8], off: u64) -> io::Result<usize> {
        match &self.block {
            Some(b) => b.read_at(buf, off),
            None => self.raw.read_at(buf, off),
        }
    }

    fn write_char(&self, buf: &[u8], off: u64) -> io::Result<usize> {
        match self.raw.write_at(buf, off) {
            Ok(n) => Ok(n),
            Err(e) => {
                // 有些内核 mtdchar 无 pwrite，退回 lseek + write
                let rc = unsafe { libc::lseek(self.raw.as_raw_fd(), off as libc::off_t, libc::SEEK_SET) };
                if rc < 0 {
                    return Err(e);
                }
                use std::io::Write;
                (&self.raw).write(buf)
            }
        }
    }

    /// Prefer block node writes; if the kernel rejects mtdblock writes (EPERM,
    /// e.g. mtdblock_ro-style driver) fall back to the char node.
    /// Returns (bytes_written, used_char_node).
    pub fn write_at_io(&self, buf: &[u8], off: u64) -> io::Result<(usize, bool)> {
        match &self.block {
            Some(b) => match b.write_at(buf, off) {
                Ok(n) => Ok((n, false)),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(libc::EPERM) => {
                    self.write_char(buf, off).map(|n| (n, true)).map_err(|e2| {
                        io::Error::new(e2.kind(), format!("block 节点写失败({e})，char 节点写也失败({e2})"))
                    })
                }
                Err(e) => Err(e),
            },
            None => self.write_char(buf, off).map(|n| (n, true)),
        }
    }

    fn read_char(&self, buf: &mut [u8], off: u64) -> io::Result<usize> {
        match self.raw.read_at(buf, off) {
            Ok(n) => Ok(n),
            Err(e) => {
                let rc = unsafe { libc::lseek(self.raw.as_raw_fd(), off as libc::off_t, libc::SEEK_SET) };
                if rc < 0 {
                    return Err(e);
                }
                use std::io::Read;
                (&self.raw).read(buf)
            }
        }
    }

    /// Read a region through the char node (coherent with mtdchar writes; the
    /// mtdblock page cache is NOT invalidated by mtdchar writes).
    pub fn read_fresh(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let mut buf = vec![0u8; len];
        let mut done = 0usize;
        while done < len {
            let n = self.read_char(&mut buf[done..], offset + done as u64)?;
            if n == 0 {
                break;
            }
            done += n;
        }
        buf.truncate(done);
        Ok(buf)
    }

    pub fn erase_size(&self) -> usize {
        self.erase_size as usize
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
    pub fn write_eraseblock_verified(&self, offset: u64, data: &[u8]) -> io::Result<bool> {
        let es = self.erase_size();
        assert_eq!(data.len(), es, "write buffer must be exactly one eraseblock");
        self.erase(offset, es as u64).map_err(|e| {
            io::Error::new(e.kind(), format!("MEMERASE 0x{:x}+0x{:x} (mtd{}) 失败: {e}", offset, es, self.partition.index))
        })?;
        let mut written = 0usize;
        let mut used_char = false;
        while written < es {
            let (n, ch) = self.write_at_io(&data[written..], offset + written as u64).map_err(|e| {
                io::Error::new(e.kind(), format!("写 0x{:x} (mtd{} 节点) 失败: {e}", offset + written as u64, self.partition.index))
            })?;
            used_char |= ch;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "write returned 0"));
            }
            written += n;
        }
        let mut back = vec![0u8; es];
        let mut read = 0usize;
        while read < es {
            // 经 char 节点写入后必须走 char 节点读回：mtdblock 页缓存不知道 char 写入
            let n = if used_char {
                self.read_char(&mut back[read..], offset + read as u64)?
            } else {
                self.read_at_io(&mut back[read..], offset + read as u64)?
            };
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
        Ok(used_char)
    }

    /// Stream a region's SHA-256 without loading it into memory.
    pub fn hash_region(&self, offset: u64, len: u64) -> io::Result<String> {
        let es = self.erase_size();
        let mut h = crate::digest::Sha256::new();
        let mut done = 0u64;
        let mut buf = vec![0u8; es];
        while done < len {
            let want = std::cmp::min(es as u64, len - done) as usize;
            let mut read = 0usize;
            while read < want {
                let n = self.block_fd().read_at(&mut buf[read..want], offset + done + read as u64)?;
                if n == 0 {
                    break;
                }
                read += n;
            }
            h.update(&buf[..read]);
            done += read as u64;
            if read < want {
                break;
            }
        }
        Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Read a region through the block device.
    pub fn read(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let mut buf = vec![0u8; len];
        let mut done = 0usize;
        while done < len {
            let n = self.read_at_io(&mut buf[done..], offset + done as u64)?;
            if n == 0 {
                break;
            }
            done += n;
        }
        buf.truncate(done);
        Ok(buf)
    }
}

/// Read the first `len` bytes of a named partition via its block node.
/// Uses a read-only open so a read-only partition can still be inspected.
pub fn read_head_by_name(name: &str, len: usize) -> io::Result<(Vec<u8>, Partition)> {
    let parts = discover()?;
    let p = parts
        .into_iter()
        .find(|x| x.name == name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no partition named '{name}'")))?;
    // Prefer the char node: on some vendor kernels /dev/mtdblockN exists but
    // open/read returns ENXIO while /dev/mtdN works.  Fall back to block node.
    let path = find_char_node(p.index)
        .or_else(|| find_block_node(p.index))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no node for mtd{}", p.index)))?;
    let f = File::open(&path)?;
    let mut buf = vec![0u8; len];
    let mut done = 0usize;
    while done < len {
        let n = f.read_at(&mut buf[done..], done as u64)?;
        if n == 0 {
            break;
        }
        done += n;
    }
    buf.truncate(done);
    Ok((buf, p))
}

/// Read `len` bytes at `offset` inside a named partition using only a
/// read-only block fd (works when DTS marks the partition read-only).
pub fn read_by_name(name: &str, offset: u64, len: usize) -> io::Result<Vec<u8>> {
    let parts = discover()?;
    let p = parts
        .into_iter()
        .find(|x| x.name == name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no partition named '{name}'")))?;
    let path = find_char_node(p.index)
        .or_else(|| find_block_node(p.index))
        .unwrap_or_else(|| format!("/dev/mtd{}", p.index));
    let f = File::open(&path)?;
    let mut buf = vec![0u8; len];
    let mut done = 0usize;
    while done < len {
        let n = f.read_at(&mut buf[done..], offset + done as u64)?;
        if n == 0 {
            break;
        }
        done += n;
    }
    buf.truncate(done);
    Ok(buf)
}
