//! Shared operations. The CLI (src/main.rs) and the web server (src/web.rs)
//! run the *same* preflight gates and the same write path - no second
//! implementation of the safety rules.
use crate::digest;
use crate::mtd::{self, Mtd, Partition};
use crate::profiles::Profile;
use std::io::{self, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;

pub fn find_boot(profile: &Profile, parts: &[Partition]) -> Option<Partition> {
    parts
        .iter()
        .find(|p| p.name == profile.boot_partition)
        .cloned()
}

pub fn region_status(profile: &Profile, mtd: &Mtd) -> Vec<String> {
    let mut lines = Vec::new();
    for region in profile.regions {
        let sha = match mtd.hash_region(region.start, region.len) {
            Ok(s) => s,
            Err(e) => {
                lines.push(format!("  {:<14} 0x{:07x}+0x{:x} READ FAIL {e}", region.name, region.start, region.len));
                continue;
            }
        };
        let verdict = if region.factory_sha256.is_empty() {
            "no gate".to_string()
        } else if region.factory_sha256.contains(&sha.as_str()) {
            "known fingerprint".to_string()
        } else {
            "UNKNOWN (not in profile)".to_string()
        };
        lines.push(format!(
            "  {:<14} 0x{:07x}+0x{:x} write={} sha={} {}",
            region.name,
            region.start,
            region.len,
            region.write,
            &sha[0..12],
            verdict
        ));
    }
    lines
}

pub fn banner_ok(profile: &Profile, mtd: &Mtd) -> bool {
    let Some(region) = profile.regions.iter().find(|r| r.name == "stage2") else { return false };
    let Ok(data) = mtd.read(region.start, region.len as usize) else { return false };
    data.windows(profile.stage2_banner.len()).any(|w| w == profile.stage2_banner.as_bytes())
}

pub fn preflight(profile: &Profile, allow_unknown: bool, enforce: bool) -> io::Result<(Mtd, Vec<Partition>)> {
    let parts = mtd::discover()?;
    let boot = find_boot(profile, &parts)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no partition named '{}'", profile.boot_partition)))?;
    if boot.erase_size != profile.erase_bytes {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("erase size {} != profile {}", boot.erase_size, profile.erase_bytes)));
    }
    if let Some(f) = mtd::flags(boot.index) {
        if f & mtd::MTD_POWERUP_LOCK != 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("mtd{} reports MTD_POWERUP_LOCK", boot.index)));
        }
        if f & mtd::MTD_NO_ERASE != 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("mtd{} reports MTD_NO_ERASE", boot.index)));
        }
    }
    let mtd = Mtd::open(boot.clone())?;
    if mtd.size != boot.size {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "partition size disagrees with MEMGETINFO"));
    }
    if !banner_ok(profile, &mtd) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("stage2 banner '{}' not found - unknown firmware variant", profile.stage2_banner)));
    }
    for region in profile.regions {
        if !region.factory_sha256.is_empty() {
            let sha = mtd.hash_region(region.start, region.len)?;
            if !region.factory_sha256.contains(&sha.as_str()) {
                if region.write {
                    println!("note: {} content differs from factory baseline (already modified?)", region.name);
                } else if enforce && !allow_unknown {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, format!("protected region {} is not a known factory fingerprint (live {}); refusing to write. Record the live value in the profile after verifying the dump, never guess.", region.name, &sha[0..16])));
                } else {
                    println!("warning: protected region {} live fingerprint {} is not in the profile (read-only is allowed)", region.name, &sha[0..16]);
                }
            }
        }
    }
    Ok((mtd, parts))
}

/// Log sink the CLI prints to and the browser UI renders.
pub struct Log(pub std::sync::Mutex<String>);
impl Log {
    pub fn new() -> Self { Self(std::sync::Mutex::new(String::new())) }
    pub fn push(&self, s: &str) {
        if let Ok(mut g) = self.0.lock() { g.push_str(s); g.push('\n'); }
    }
    pub fn take(&self) -> String { std::mem::take(&mut *self.0.lock().unwrap()) }
}

/// Kernel release gate: the family ships 4.1.25+ .. 4.19.136, and this binary
/// is built for those; a device running something else is not our target.
pub fn check_kernel(profile: &Profile, enforce: bool) -> io::Result<()> {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let release = release.trim().to_string();
    let want = profile.kernel_release.trim_end_matches('+').to_string();
    let prefix: String = want.split('.').take(2).collect::<Vec<_>>().join(".");
    if release.starts_with(&prefix) {
        return Ok(());
    }
    let msg = format!("内核 {} 与 profile 要求 {} 不符", release, profile.kernel_release);
    if enforce {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{msg}；确认无误请用命令行 --ignore-kernel-version")));
    }
    println!("warning: {msg}");
    Ok(())
}

pub fn verify_manifest(path: &str, parts: &[Partition]) -> io::Result<()> {
    let text = std::fs::read_to_string(path)?;
    let mut entries = 0usize;
    let mut seen_boot = false;
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(sha), Some(file)) = (it.next(), it.next()) else { continue };
        if Path::new(file).exists() {
            let data = std::fs::read(file)?;
            if digest::sha256_hex(&data) != sha {
                return Err(io::Error::new(io::ErrorKind::InvalidData, format!("manifest entry {file} does not match its recorded sha256")));
            }
            entries += 1;
            if file.contains("-boot-") || file.contains("-u-boot-") {
                seen_boot = true;
            }
        } else {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("manifest lists missing file {file}")));
        }
    }
    let _ = parts;
    if entries < 2 || !seen_boot {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "manifest too thin: need every partition plus the boot partition"));
    }
    Ok(())
}

pub fn cmd_backup(profile: &Profile, out: &str, only: &[u32]) -> io::Result<()> {
    std::fs::create_dir_all(out)?;
    let parts = mtd::discover()?;
    let mut manifest = String::new();
    for p in &parts {
        if !only.is_empty() && !only.contains(&p.index) {
            println!("skipping mtd{} {} (--only)", p.index, p.name);
            continue;
        }
        let m = Mtd::open(p.clone())?;
        let name = format!("mtd{}-{}.bin", p.index, p.name.replace(' ', "_"));
        let path = Path::new(out).join(&name);
        // Stream one erase block at a time: this device family has 512 MiB RAM
        // and partitions up to 256 MiB; never buffer a whole partition.
        let es = m.erase_size();
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path)?);
        let mut hasher = digest::Sha256::new();
        let mut block = vec![0u8; es];
        let mut offset = 0u64;
        let mut written = 0u64;
        let mut bad = 0usize;
        while offset < p.size {
            let want = std::cmp::min(es as u64, p.size - offset) as usize;
            let mut read = 0usize;
            while read < want {
                let n = m.block_fd().read_at(&mut block[read..want], offset + read as u64)?;
                if n == 0 {
                    break;
                }
                read += n;
            }
            if m.is_bad(offset) {
                bad += 1;
            }
            file.write_all(&block[..read])?;
            hasher.update(&block[..read]);
            written += read as u64;
            if read < want {
                break;
            }
            offset += read as u64;
        }
        file.flush()?;
        drop(file);
        let sha = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
        println!("backed up mtd{} {} -> {} ({} bytes, {} bad blocks)", p.index, p.name, name, written, bad);
        manifest.push_str(&format!("{sha}  {name}\n"));
    }
    let stamp = format!("{}.sha256", profile.id);
    std::fs::write(Path::new(out).join(&stamp), manifest)?;
    println!("manifest: {}/{}", out, stamp);
    Ok(())
}

pub fn region_is_blank(mtd: &Mtd, start: u64, len: u64) -> io::Result<bool> {
    let es = mtd.erase_size();
    let mut block = vec![0u8; es];
    let mut done = 0u64;
    while done < len {
        let want = std::cmp::min(es as u64, len - done) as usize;
        mtd.block_fd().read_at(&mut block[..want], start + done)?;
        if !block[..want].iter().all(|b| *b == 0xff) {
            return Ok(false);
        }
        done += want as u64;
    }
    Ok(true)
}

pub fn write_region(mtd: &Mtd, start: u64, len: u64, data: &[u8]) -> io::Result<()> {
    let es = mtd.erase_size() as u64;
    if start % es != 0 || len % es != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("region 0x{start:x}+0x{len:x} is not erase-block aligned")));
    }
    let mut block_index = 0u64;
    loop {
        let off = start + block_index * es;
        if off >= start + len {
            break;
        }
        if mtd.is_bad(off) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("eraseblock at 0x{off:x} is marked bad; pick a different slot, do not force")));
        }
        let mut block = mtd.read(off, es as usize)?;
        let rel = (off - start) as usize;
        let take = std::cmp::min(es as usize, data.len().saturating_sub(rel));
        if take > 0 {
            block[0..take].copy_from_slice(&data[rel..rel + take]);
        }
        mtd.write_eraseblock_verified(off, &block)?;
        block_index += 1;
    }
    Ok(())
}

/// Brick guard for the flash lane: every U-Boot image we publish carries a 32-byte
/// 32-byte header (magic ZXB1 + model id + length + CRC32 of the payload). Flashing only
/// accepts an image whose header names THIS machine. Raw images without a header
/// are rejected unless the operator explicitly passes --allow-unknown.
pub const UBOOT_MAGIC: &[u8; 4] = b"ZXB1";

pub fn pack_uboot(model: &str, raw: &[u8]) -> io::Result<Vec<u8>> {
    if model.len() > 15 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "model id too long"));
    }
    let mut out = Vec::with_capacity(32 + raw.len());
    out.extend_from_slice(UBOOT_MAGIC);
    let mut id = [0u8; 16];
    id[..model.len()].copy_from_slice(model.as_bytes());
    out.extend_from_slice(&id);
    out.extend_from_slice(&1u16.to_le_bytes()); // header version
    out.extend_from_slice(&0u16.to_le_bytes()); // flags
    out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    out.extend_from_slice(&crate::digest::crc32(raw).to_le_bytes());
    out.extend_from_slice(raw);
    Ok(out)
}

pub fn unpack_uboot(expected_model: &str, data: &[u8]) -> io::Result<Vec<u8>> {
    if data.len() < 32 || &data[..4] != UBOOT_MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            "镜像无 ZXB1 机型头：拒绝写入（防变砖）。请先用 zx-stock2ubi pack --model <机型> 打包"));
    }
    let id = &data[4..20];
    let id = std::str::from_utf8(&id[..id.iter().position(|&c| c == 0).unwrap_or(id.len())])
        .unwrap_or("")
        .to_string();
    if id != expected_model {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            format!("镜像机型不匹配：镜像标 {}，本机识别为 {}；拒绝写入（防变砖）", id, expected_model)));
    }
    let len = u32::from_le_bytes([data[24], data[25], data[26], data[27]]) as usize;
    if len != data.len() - 32 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "镜像长度与头部不符"));
    }
    let crc = u32::from_le_bytes([data[28], data[29], data[30], data[31]]);
    let raw = &data[32..];
    if crate::digest::crc32(raw) != crc {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "镜像 CRC 校验失败"));
    }
    Ok(raw.to_vec())
}
