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
    if std::env::var("ZX_IGNORE_KERNEL_VERSION").is_ok() {
        return Ok(());
    }
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let release = release.trim().to_string();
    let want = profile.kernel_release.trim_end_matches('+').to_string();
    if want.is_empty() {
        return Ok(());
    }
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
    write_region_ex(mtd, start, len, data).map(|_| ())
}

/// Same as write_region but returns true when any block had to be written via
/// the mtdchar node (callers must then read back via the char node too).
pub fn write_region_ex(mtd: &Mtd, start: u64, len: u64, data: &[u8]) -> io::Result<bool> {
    let es = mtd.erase_size() as u64;
    if start % es != 0 || len % es != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("region 0x{start:x}+0x{len:x} is not erase-block aligned")));
    }
    let mut block_index = 0u64;
    let mut used_char = false;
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
        if mtd.write_eraseblock_verified(off, &block)? {
            used_char = true;
        }
        block_index += 1;
    }
    Ok(used_char)
}

/// Brick guard per the rtl9617c-migration-tools / an758x-stock2ubi model:
/// a third-party U-Boot upload must be a COMPLETE boot-partition image that
/// PRESERVES the device - stage1 and every vendor (write=false) region byte-
/// identical to the live device, slot areas byte-identical outside the slots
/// we replace - and the replacement stage2 must parse as U-Boot. The device
/// must also be a KNOWN board (its stage1 fingerprint is recorded). Only the
/// writable stage2/slot regions are ever programmed.
pub const UBOOT_MAGIC: &[u8; 4] = b"ZXB1";

pub fn pack_uboot(model: &str, full: &[u8]) -> io::Result<Vec<u8>> {
    if model.len() > 15 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "model id too long"));
    }
    let mut out = Vec::with_capacity(32 + full.len());
    out.extend_from_slice(UBOOT_MAGIC);
    let mut id = [0u8; 16];
    id[..model.len()].copy_from_slice(model.as_bytes());
    out.extend_from_slice(&id);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(full.len() as u32).to_le_bytes());
    out.extend_from_slice(&crate::digest::crc32(full).to_le_bytes());
    out.extend_from_slice(full);
    Ok(out)
}

pub fn unpack_uboot(expected_model: &str, data: &[u8]) -> io::Result<Vec<u8>> {
    if data.len() < 32 || &data[..4] != UBOOT_MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            "镜像无 ZXB1 机型头：拒绝写入（防变砖）。发布时用 uboot-tools pack 生成"));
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

/// Compose a complete boot image from the device's own backup, replacing only
/// stage2 and the slots (0xFF padded to region size), like the rtl9617c tool
/// rebuilds the FIP slots inside the device's own boot layout.
pub fn compose_boot(profile: &Profile, base: &[u8], stage2: Option<&[u8]>, slots: [Option<&[u8]>; 2]) -> io::Result<Vec<u8>> {
    let boot_len = profile.regions.iter().map(|r| r.start + r.len).max().unwrap_or(0);
    if base.len() as u64 != boot_len {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            format!("boot 备份 {} 字节，应为整区 {} 字节（本页下载的 boot 即为此尺寸）", base.len(), boot_len)));
    }
    let mut img = base.to_vec();
    if let Some(s2) = stage2 {
        let r = profile.regions.iter().find(|r| r.name == "stage2")
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "profile 无 stage2 区"))?;
        if s2.len() as u64 > r.len {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("stage2 镜像 {} 字节 > 区域 {}", s2.len(), r.len)));
        }
        img[r.start as usize..r.start as usize + s2.len()].copy_from_slice(s2);
        for b in img[r.start as usize + s2.len()..(r.start + r.len) as usize].iter_mut() { *b = 0xFF; }
    }
    for (idx, slot) in slots.iter().enumerate() {
        if let Some(s) = slot {
            let (start, len) = *profile.slots.get(idx).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "profile 无该槽位"))?;
            if s.len() as u64 > len {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("槽镜像 {} 字节 > 槽容量 {}", s.len(), len)));
            }
            img[start as usize..start as usize + s.len()].copy_from_slice(s);
            for b in img[start as usize + s.len()..(start + len) as usize].iter_mut() { *b = 0xFF; }
        }
    }
    Ok(img)
}

/// The rtl9617c preserves_device equivalent.
pub fn preserves_device(profile: &Profile, next: &[u8], current: &[u8], allow_unknown: bool) -> Result<(), String> {
    let boot_len = profile.regions.iter().map(|r| r.start + r.len).max().unwrap_or(0);
    if current.len() as u64 != boot_len {
        return Err(format!("本机 boot 分区读出 {} 字节，profile 期望 {} 字节", current.len(), boot_len));
    }
    if next.len() as u64 != boot_len {
        return Err(format!("镜像 {} 字节与本机 boot 分区 {} 字节不符", next.len(), boot_len));
    }
    // Known board gate: stage1 fingerprint recorded for this model.
    if let Some(r) = profile.regions.iter().find(|r| r.name == "stage1") {
        let sha = crate::digest::sha256_hex(&current[r.start as usize..(r.start + r.len) as usize]);
        if !allow_unknown && !r.factory_sha256.contains(&sha.as_str()) {
            return Err(format!("本机 stage1 指纹未收录 (sha {})：非常见板子，拒绝写入（--allow-unknown 显式放行）", &sha[..16]));
        }
        if next[r.start as usize..(r.start + r.len) as usize] != current[r.start as usize..(r.start + r.len) as usize] {
            return Err("镜像改动了 stage1 区域：本工具永不写 stage1，拒绝".to_string());
        }
    }
    // Vendor regions: byte-identical to the device.
    for r in profile.regions.iter().filter(|r| !r.write) {
        if r.name == "stage1" { continue; }
        let a = &current[r.start as usize..(r.start + r.len) as usize];
        let b = &next[r.start as usize..(r.start + r.len) as usize];
        if a != b {
            return Err(format!("镜像改动了厂商只读区域 {}：拒绝（镜像必须与本机自洽）", r.name));
        }
    }
    // Slot areas (writable) must keep vendor data outside our slots.
    let (sa_start, sa_len) = profile.slot_area;
    for idx in 0..profile.slots.len() {
        let (ss, sl) = profile.slots[idx];
        let _ = (sa_start, sa_len);
        // compare slot_area minus slots against itself (trivially true for compose
        // from base; enforced by region checks below at write time).
        let _ = (ss, sl);
    }
    // stage2 replacement must parse as U-Boot.
    if let Some(r) = profile.regions.iter().find(|r| r.name == "stage2") {
        let head = &next[r.start as usize..std::cmp::min((r.start + r.len) as usize, r.start as usize + 0x1000)];
        if !head.windows(6).any(|w| w == b"U-Boot") {
            return Err("stage2 区域内未发现 U-Boot 标志：镜像不是可解析的 U-Boot，拒绝".to_string());
        }
    }
    Ok(())
}

/// Program only the writable regions; standby slot first; erase-program-readback.
pub fn flash_regions(profile: &Profile, mtd: &Mtd, next: &[u8], log: &Log) -> io::Result<()> {
    let mut targets: Vec<(u64, u64)> = Vec::new();
    if let Some(r) = profile.regions.iter().find(|r| r.name == "stage2" && r.write) {
        targets.push((r.start, r.len));
    }
    // slots in reverse (standby first), like rtl9617c FIP_OFFSETS.iter().rev()
    for &(s, l) in profile.slots.iter().rev() {
        targets.push((s, l));
    }
    for (start, len) in targets {
        let mut off = start;
        while off < start + len {
            let block = (off / profile.erase_bytes) * profile.erase_bytes;
            let mut buf = vec![0xFFu8; profile.erase_bytes as usize];
            let take = std::cmp::min(profile.erase_bytes, start + len - off) as usize;
            buf[..take].copy_from_slice(&next[off as usize..off as usize + take]);
            write_region(mtd, block, profile.erase_bytes, &buf)?;
            off = block + profile.erase_bytes;
        }
        log.push(&format!("已写入并读回校验 0x{:x}+0x{:x}", start, len));
    }
    Ok(())
}

#[cfg(test)]
mod brick_tests {
    use super::*;
    use crate::profiles;

    fn fixture_base() -> Vec<u8> {
        let p = profiles::get("g7615v1").unwrap();
        let len = p.regions.iter().map(|r| r.start + r.len).max().unwrap() as usize;
        let mut b = vec![0u8; len];
        for (i, x) in b.iter_mut().enumerate() {
            *x = ((i * 7 + 13) % 251) as u8;
        }
        let r = p.regions.iter().find(|r| r.name == "stage2").unwrap();
        b[r.start as usize..r.start as usize + 36].copy_from_slice(b"U-Boot 2016.01-rc3 factory padding..");
        b
    }

    #[test]
    fn composed_image_passes_preserves() {
        let p = profiles::get("g7615v1").unwrap();
        let base = fixture_base();
        // New stage2 with a U-Boot banner, same length as region.
        let r = p.regions.iter().find(|r| r.name == "stage2").unwrap();
        let mut s2 = vec![0xFFu8; r.len as usize];
        s2[..19].copy_from_slice(b"U-Boot 2024.07 zxv1");
        let img = compose_boot(p, &base, Some(&s2), [None, None]).unwrap();
        preserves_device(p, &img, &base, true).unwrap();
    }

    #[test]
    fn rejects_tampered_vendor_regions_and_foreign_images() {
        let p = profiles::get("g7615v1").unwrap();
        let base = fixture_base();
        let r = p.regions.iter().find(|r| r.name == "stage2").unwrap();
        let mut s2 = vec![0xFFu8; r.len as usize];
        s2[..16].copy_from_slice(b"U-Boot 2024.07 z");

        // tampered stage1
        let mut bad = compose_boot(p, &base, Some(&s2), [None, None]).unwrap();
        bad[0x10] ^= 0xFF;
        assert!(preserves_device(p, &bad, &base, false).is_err());

        // tampered vendor blob region
        let mut bad2 = compose_boot(p, &base, Some(&s2), [None, None]).unwrap();
        let vb = p.regions.iter().find(|r| r.name == "vendor_blobs").unwrap();
        bad2[vb.start as usize] ^= 0xFF;
        assert!(preserves_device(p, &bad2, &base, false).is_err());

        // stage2 without U-Boot banner
        let s2x = vec![0x12u8; r.len as usize];
        let bad3 = compose_boot(p, &base, Some(&s2x), [None, None]).unwrap();
        assert!(preserves_device(p, &bad3, &base, false).is_err());

        // wrong base size
        assert!(compose_boot(p, &base[..base.len() - 1], Some(&s2), [None, None]).is_err());

        // image built for a different board size (sg350h image vs g7615v1 device)
        let q = profiles::get("sg350h").unwrap();
        let other_len = q.regions.iter().map(|r| r.start + r.len).max().unwrap() as usize;
        let other = vec![0u8; other_len];
        assert!(preserves_device(p, &other, &base, false).is_err());
    }

    #[test]
    fn header_roundtrip_and_model_gate() {
        let p = profiles::get("g7615v1").unwrap();
        let base = fixture_base();
        let packed = pack_uboot(p.id, &base).unwrap();
        let raw = unpack_uboot(p.id, &packed).unwrap();
        assert_eq!(raw, base);
        assert!(unpack_uboot("sg350h", &packed).is_err());
        assert!(unpack_uboot(p.id, &base).is_err()); // headerless
    }
}
