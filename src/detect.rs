// SPDX-License-Identifier: GPL-2.0-only
//! Auto-detection: model, chip, RAM, flash - straight off the live device.
//! No --profile needed: the partition-table signature plus the read-only stage1
//! fingerprint identify the machine. Unknown fingerprints never select a profile.
use std::fs;
use std::io::{self, Read};

use crate::mtd::{self};
use crate::profiles::{self, Profile};

#[derive(Debug)]
pub struct SysInfo {
    pub partitions: Vec<(String, u64, u64, u64)>, // name, phys offset, size, erase_size
    pub kernel: String,
    pub mem_kib: u64,
    /// Physical DRAM from the device tree memory@ node (MemTotal is the vendor-
    /// reserved userspace share, not the hardware size).
    pub mem_hw_kib: u64,
    pub cpu_line: String,
}

fn read_str(path: &str) -> io::Result<String> {
    let mut s = String::new();
    fs::File::open(path)?.read_to_string(&mut s)?;
    Ok(s)
}

pub fn collect() -> io::Result<SysInfo> {
    let parts = mtd::discover()?;
    let partitions: Vec<(String, u64, u64, u64)> =
        parts.iter().map(|m| (m.name.clone(), m.offset.unwrap_or(0), m.size, m.erase_size)).collect();

    let version = read_str("/proc/version").unwrap_or_default();
    let kernel = version
        .split_whitespace()
        .nth(2)
        .filter(|t| t.chars().next().map(char::is_numeric).unwrap_or(false))
        .unwrap_or("?")
        .to_string();

    let mem_kib = read_str("/proc/meminfo")
        .unwrap_or_default()
        .lines()
        .find(|l| l.starts_with("MemTotal"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    let cpu_line = read_str("/proc/cpuinfo")
        .unwrap_or_default()
        .lines()
        .find(|l| l.starts_with("system type") || l.starts_with("model name"))
        .map(|l| l.split_once(':').map(|(_, v)| v.trim().to_string()).unwrap_or_default())
        .unwrap_or_default();

    let mem_hw_kib = detect_hw_mem().unwrap_or(mem_kib);

    Ok(SysInfo { partitions, kernel, mem_kib, mem_hw_kib, cpu_line })
}

/// /proc/device-tree memory@ nodes -> physical DRAM bytes.
/// Honors #address-cells/#size-cells from the root (the family mixes 32-bit and
/// 64-bit cell layouts, and boards with several memory@ banks must sum banks,
/// not every 32-bit word).
fn detect_hw_mem() -> Option<u64> {
    let cells = |name: &str| -> u64 {
        std::fs::read(format!("/proc/device-tree/{name}"))
            .ok()
            .filter(|v| v.len() == 4)
            .map(|v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]) as u64)
            .unwrap_or(2)
    };
    let ac = cells("#address-cells");
    let sc = cells("#size-cells");
    let stride = (ac + sc) * 4;
    if stride == 0 {
        return None;
    }
    let entries = std::fs::read_dir("/proc/device-tree").ok()?;
    let mut total = 0u64;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("memory@") && name != "memory" {
            continue;
        }
        let Ok(reg) = std::fs::read(e.path().join("reg")) else { continue };
        let mut i = 0usize;
        while i + stride as usize <= reg.len() {
            // size = last sc cells of the entry, big endian.
            let mut size = 0u64;
            let base = i + (ac as usize) * 4;
            for c in 0..sc as usize {
                size = (size << 8) | reg[base + c] as u64;
            }
            total += size;
            i += stride as usize;
        }
    }
    if total > 0 {
        Some(total / 1024)
    } else {
        None
    }
}

/// 机型匹配：有物理地址特征时按「保留分区 地址+大小」匹配——不看分区数量、
/// 名字和 /proc/mtd 顺序（SG350H：boot@0 2M / kernel1@0x2200000 32M /
/// others(mt7)@0x4200000 6M / parameter tags@0x4800000 4M / GN25L95@0xff00000 1M）。
/// 原厂 15 分区、ZWRT 官方 7 分区、自编 9 分区都命中同一组地址。
/// 没有物理特征的旧 profile 退回按 (名字, 大小) 全命中匹配。
fn signature_matches(p: &Profile, info: &SysInfo) -> bool {
    if !p.phys_features.is_empty() {
        return p.phys_features.iter().all(|(off, size)| {
            info.partitions
                .iter()
                .any(|(_n, po, ps, _)| *po == *off && *ps == *size)
        });
    }
    !p.mtd_signature.is_empty()
        && p.mtd_signature
            .iter()
            .all(|(n, s)| info.partitions.iter().any(|(pn, _, ps, _)| pn == n && ps == s))
}

/// BootImageNum 内容特征：profile 标了 bootimagenum 时，按地址+大小找到 mt7(others)，
/// 要求开头确有 ASCII `BootImageNum=` 文本标记。
fn bootimagenum_present(p: &Profile) -> bool {
    let Some(spec) = &p.bootimagenum else { return true };
    let Ok(parts) = mtd::discover() else { return false };
    let Some(part) = parts.iter().find(|x| x.offset == Some(spec.phys) && x.size == spec.size) else {
        return false;
    };
    let Ok(buf) = mtd::read_by_name(&part.name, 0, 0x100) else { return false };
    buf.windows(b"BootImageNum=".len()).any(|w| w == b"BootImageNum=")
}

fn stage1_fingerprint(p: &Profile) -> Option<String> {
    let region = p.regions.iter().find(|r| r.name == "stage1")?;
    let buf = mtd::read_by_name(p.boot_partition, region.start, region.len as usize).ok()?;
    if buf.len() == region.len as usize {
        Some(crate::digest::sha256_hex(&buf))
    } else {
        None
    }
}

fn stage1_known(p: &Profile) -> bool {
    match stage1_fingerprint(p) {
        Some(h) => p
            .regions
            .iter()
            .any(|r| r.name == "stage1" && r.factory_sha256.contains(&h.as_str())),
        None => false,
    }
}

/// The answer must be unique. No guess on ties.
pub fn detect(info: &SysInfo) -> Result<(&'static Profile, Vec<String>), String> {
    let erase = info.partitions.first().map(|(_, _, _, e)| *e).unwrap_or(0);
    let candidates: Vec<&'static Profile> = profiles::all()
        .iter()
        .map(|(_, p)| *p)
        .filter(|p| p.erase_bytes == erase && signature_matches(p, info) && bootimagenum_present(p))
        .collect();

    if candidates.is_empty() {
        let hits: Vec<&'static Profile> = profiles::all()
            .iter()
            .map(|(_, p)| *p)
            .filter(|p| stage1_known(p))
            .collect();
        if hits.len() == 1 {
            return Ok((
                hits[0],
                vec![format!("分区签名未收录，已用 stage1 指纹识别（内核 {}）", info.kernel)],
            ));
        }
        return Err(format!(
            "无法识别机型：分区签名与 stage1 指纹均无唯一匹配（分区 {} 个，内核 {}）",
            info.partitions.len(),
            info.kernel
        ));
    }
    if candidates.len() > 1 {
        let hits: Vec<&'static Profile> = candidates.iter().filter(|p| stage1_known(p)).cloned().collect();
        if hits.len() == 1 {
            return Ok((hits[0], vec!["签名重叠，已用 stage1 指纹消歧".to_string()]));
        }
        return Err(format!(
            "多个候选机型无法消歧：{}",
            candidates.iter().map(|p| p.id).collect::<Vec<_>>().join(", ")
        ));
    }
    let p = candidates[0];
    let mut notes = Vec::new();
    if !p.kernel_release.is_empty() && info.kernel != p.kernel_release {
        notes.push(format!(
            "内核实测 {}，profile 基线 {}（工具只用 4.1 通用接口，不影响读写）",
            info.kernel, p.kernel_release
        ));
    }
    Ok((p, notes))
}

pub fn render_header(p: &Profile, info: &SysInfo, notes: &[String]) -> String {
    // 闪存总大小 = 所有分区 (物理偏移 + 大小) 的最大结束地址（不能用第一个分区）。
    let flash = info.partitions.iter().map(|(_, o, s, _)| o + s).max().unwrap_or(0);
    let erase = info.partitions.iter().map(|(_, _, _, e)| *e).max().unwrap_or(0);
    // System-visible memory is the honest number at this stage; true DRAM is a
    // u-boot-stage probe (owner directive 2026-12-08).
    let dram = format!("内存 {} MiB", info.mem_kib / 1024);
    let mut head = format!(
        "机型 {} ｜ 芯片 {} ｜ {} ｜ 闪存 {} MiB (擦除 {} KiB) ｜ 内核 {}",
        p.title,
        if info.cpu_line.is_empty() { p.soc.to_string() } else { info.cpu_line.clone() },
        dram,
        flash / 1048576,
        erase / 1024,
        info.kernel
    );
    for n in notes {
        head.push_str(" ｜ ");
        head.push_str(n);
    }
    head
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(list: &[(&str, u64, u64)]) -> Vec<(String, u64, u64, u64)> {
        list.iter().map(|(n, o, s)| (n.to_string(), *o, *s, 131072)).collect()
    }
    fn info_with(parts: Vec<(String, u64, u64, u64)>, kernel: &str) -> SysInfo {
        SysInfo { partitions: parts, kernel: kernel.into(), mem_kib: 256 * 1024, mem_hw_kib: 512 * 1024, cpu_line: String::new() }
    }
    // 三种固件布局（同一组保留分区地址+大小，其它区不同）
    fn stock_layout() -> SysInfo {
        // 原厂 15 分区：保留区地址与 ZWRT 官方一致（boot@0 2M、kernel0@0x200000 32M、
        // kernel1@0x2200000 32M、others@0x4200000 6M、parameter tags@0x4800000 4M、
        // 其余 usercfg/middleware/wlan/phoneapp/osgi/plugin_data… 填满 0x4c00000..0xff00000 179M、
        // GN25L95_datas@0xff00000 1M）；/proc/mtd 顺序里 parameter tags 排 mtd2 不影响。
        info_with(parts(&[
            ("boot", 0x0, 0x200000), ("parameter tags", 0x4800000, 0x400000),
            ("kernel0", 0x200000, 0x2000000), ("middleware", 0x4c00000, 0x400000),
            ("usercfg", 0x5000000, 0x800000), ("kernel1", 0x2200000, 0x2000000),
            ("others", 0x4200000, 0x600000), ("GN25L95_datas", 0xff00000, 0x100000),
        ]), "4.19.136")
    }
    // ZWRT 官方 DTS（上游 zx279133-star-sg350h.dts）：boot/ubiconcat0/kernel1/others/parameter tags/ubiconcat1/GN25L95
    fn official_layout() -> SysInfo {
        info_with(parts(&[
            ("boot", 0x0, 0x200000), ("ubiconcat0", 0x200000, 0x2000000),
            ("kernel1", 0x2200000, 0x2000000), ("others", 0x4200000, 0x600000),
            ("parameter tags", 0x4800000, 0x400000), ("ubiconcat1", 0x4c00000, 0xb300000),
            ("GN25L95_datas", 0xff00000, 0x100000),
        ]), "7.3.7")
    }
    // 自编 ZWRT 9 分区（实机 2026-12-19）
    fn ours_layout() -> SysInfo {
        info_with(parts(&[
            ("boot", 0x0, 0x200000), ("loader", 0x200000, 0x200000),
            ("ubiconcat0", 0x400000, 0x1e00000), ("kernel1", 0x2200000, 0x2000000),
            ("others", 0x4200000, 0x600000), ("parameter tags", 0x4800000, 0x400000),
            ("ubiconcat1", 0x4c00000, 0xb300000), ("GN25L95_datas", 0xff00000, 0x100000),
            ("ubi", 0x0, 0xd100000),
        ]), "7.3.7")
    }

    #[test]
    fn sg350h_matches_by_reserved_address_and_size() {
        let p = crate::profiles::get("sg350h").unwrap();
        assert!(signature_matches(p, &stock_layout()));
        assert!(signature_matches(p, &official_layout()));
        assert!(signature_matches(p, &ours_layout()));
    }

    #[test]
    fn sg350h_rejects_wrong_others_size_or_address() {
        let p = crate::profiles::get("sg350h").unwrap();
        // mt7 大小不对 → 不认
        let mut bad = official_layout();
        for (n, _o, s, _e) in bad.partitions.iter_mut() { if n == "others" { *s = 0x400000; } }
        assert!(!signature_matches(p, &bad));
        // 地址不对 → 不认
        let mut bad2 = ours_layout();
        for (_n, o, _s, _e) in bad2.partitions.iter_mut().take(5) { if *_n == "others" { *o = 0x5000000; } }
        assert!(!signature_matches(p, &bad2));
    }

    #[test]
    fn legacy_skd848_does_not_match_sg350h() {
        let skd = crate::profiles::get("skd848").unwrap();
        // SKD848 now carries phys_features (kernel-slot mode); supply real
        // physical offsets from profiles/skd848.json so the test fixture
        // reflects /proc/mtd instead of offset=0 placeholders.
        let parts: Vec<(String, u64, u64, u64)> = vec![
            ("u-boot".into(), 0x0, 0x200000, 131072),
            ("kernel0".into(), 0x200000, 0x2000000, 131072),
            ("kernel1".into(), 0x2200000, 0x2000000, 131072),
            ("others".into(), 0x4200000, 0x600000, 131072),
            ("parameter tags".into(), 0x4800000, 0x400000, 131072),
            ("usercfg".into(), 0x4c00000, 0x800000, 131072),
            ("middleware".into(), 0x5400000, 0x400000, 131072),
            ("wlan".into(), 0x5800000, 0x400000, 131072),
            ("phoneapp".into(), 0x5c00000, 0x200000, 131072),
            ("phoneapp1".into(), 0x5e00000, 0x200000, 131072),
            ("osgi".into(), 0x6000000, 0x1e00000, 131072),
            ("osgi1".into(), 0x7e00000, 0x1e00000, 131072),
            ("plugin_data".into(), 0x9c00000, 0x6000000, 131072),
            ("awifi".into(), 0xfc00000, 0x400000, 131072),
        ];
        let info = info_with(parts, "4.19.135");
        assert!(signature_matches(skd, &info));
        assert!(!signature_matches(crate::profiles::get("sg350h").unwrap(), &info));
    }

    #[test]
    fn header_renders_all_four_facts() {
        let p = crate::profiles::get("sg350h").unwrap();
        let info = official_layout();
        let head = render_header(p, &info, &[]);
        assert!(head.contains("机型 ZTE ZXHN SG350H"));
        assert!(head.contains("内存 256 MiB"));
        assert!(head.contains("闪存 256 MiB"), "head={head}");
    }
}
