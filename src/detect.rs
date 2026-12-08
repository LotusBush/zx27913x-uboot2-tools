// SPDX-License-Identifier: GPL-2.0-only
//! Auto-detection: model, chip, RAM, flash - straight off the live device.
//! No --profile needed: the partition-table signature plus the read-only stage1
//! fingerprint identify the machine. Unknown fingerprints never select a profile.
use std::fs;
use std::io::{self, Read};

use crate::mtd::{self, Mtd};
use crate::profiles::{self, Profile};

#[derive(Debug)]
pub struct SysInfo {
    pub partitions: Vec<(String, u64, u64)>, // name, size, erase_size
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
    let partitions: Vec<(String, u64, u64)> =
        parts.iter().map(|m| (m.name.clone(), m.size, m.erase_size)).collect();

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

fn signature_matches(p: &Profile, info: &SysInfo) -> bool {
    !p.mtd_signature.is_empty()
        && p.mtd_signature.len() == info.partitions.len()
        && p.mtd_signature
            .iter()
            .zip(info.partitions.iter())
            .all(|((n, s), (pn, ps, _))| n == pn && s == ps)
}

fn stage1_fingerprint(p: &Profile) -> Option<String> {
    let region = p.regions.iter().find(|r| r.name == "stage1")?;
    let part = mtd::discover().ok()?;
    let part = part.iter().find(|x| x.name == p.boot_partition).cloned()?;
    let mtd = Mtd::open(part).ok()?;
    let buf = mtd.read(region.start, region.len as usize).ok()?;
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
    let erase = info.partitions.first().map(|(_, _, e)| *e).unwrap_or(0);
    let candidates: Vec<&'static Profile> = profiles::all()
        .iter()
        .map(|(_, p)| *p)
        .filter(|p| p.erase_bytes == erase && signature_matches(p, info))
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
    if info.kernel != p.kernel_release {
        notes.push(format!(
            "内核实测 {}，profile 基线 {}（工具只用 4.1 通用接口，不影响读写）",
            info.kernel, p.kernel_release
        ));
    }
    Ok((p, notes))
}

pub fn render_header(p: &Profile, info: &SysInfo, notes: &[String]) -> String {
    let flash = info.partitions.first().map(|(_, s, _)| *s).unwrap_or(0);
    let erase = info.partitions.first().map(|(_, _, e)| *e).unwrap_or(0);
    let dram = if p.dram_mib > 0 {
        format!("内存 {} MiB (可用 {} MiB)", p.dram_mib, info.mem_kib / 1024)
    } else if info.mem_hw_kib / 1024 > 0 && info.mem_hw_kib != info.mem_kib {
        format!("内存 {} MiB (可用 {} MiB)", info.mem_hw_kib / 1024, info.mem_kib / 1024)
    } else {
        format!("内存 可用 {} MiB (硬件容量未取证)", info.mem_kib / 1024)
    };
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

    fn info_from(profile_id: &str) -> SysInfo {
        let p = crate::profiles::get(profile_id).unwrap();
        SysInfo {
            partitions: p.mtd_signature.iter().map(|(n, s)| (n.to_string(), *s, p.erase_bytes)).collect(),
            kernel: p.kernel_release.to_string(),
            mem_kib: 256 * 1024,
            mem_hw_kib: 512 * 1024,
            cpu_line: String::new(),
        }
    }

    #[test]
    fn sg350h_and_skd848_signatures_are_unique() {
        for id in ["sg350h", "skd848"] {
            let p = crate::profiles::get(id).unwrap();
            assert!(!p.mtd_signature.is_empty());
        }
        let a = crate::profiles::get("sg350h").unwrap().mtd_signature;
        let b = crate::profiles::get("skd848").unwrap().mtd_signature;
        // The two ZX279131/33 tables differ; detection must not be ambiguous.
        assert_ne!(a, b);
        assert!(signature_matches(crate::profiles::get("sg350h").unwrap(), &info_from("sg350h")));
        assert!(!signature_matches(crate::profiles::get("sg350h").unwrap(), &info_from("skd848")));
    }

    #[test]
    fn header_renders_all_four_facts() {
        let p = crate::profiles::get("sg350h").unwrap();
        let info = info_from("sg350h");
        let head = render_header(p, &info, &[]);
        assert!(head.contains("机型 ZTE ZXHN SG350H"));
        assert!(head.contains("内存 512 MiB (可用 256 MiB)"));
        assert!(head.contains("闪存 256 MiB"));
        assert!(head.contains("内核 4.19.136"));
    }
}
