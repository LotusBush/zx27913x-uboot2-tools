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

/* ---------------- 设备名识别（创维/兄弟机型） ----------------
 * parameter tags 分区 JFFS2 的 paramtag 是 TAGH0201 结构：
 *   "TAGH0201" + 12 字节头（4 zero + CRC32 + 总长）后接条目；
 *   条目 = u16 tag + u16 vlen + u16 vlen(重复) + value(vlen) + 4 字节对齐填充。
 * 创维(SKYW)子方案：2183 = 型号（如 "SK-D848"）；516/32774 = 备用型号。
 * 读取优先级：parameter tags 分区 → Linux 设备名（device-tree model/compatible、
 * /tmp/sysinfo/model）。两者都读不到就是未识别，不再靠分区签名猜机型。 */

/// 归一化机型名：大写 ASCII 字母数字（"SK-D848" / "SKD848 (ZX279131)" → "SKD848"）。
pub fn normalize_model(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// 从设备名字符串取机型 token："SKD848 (ZX279131)" → "SKD848"；
/// "zte,skd848" → "SKD848"；"SK-D848" → "SKD848"。
pub fn model_token(raw: &str) -> String {
    let s = raw.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    let tail = s.rsplit(',').next().unwrap_or(s);
    let head = tail.split('(').next().unwrap_or(tail).trim();
    normalize_model(head.split_whitespace().next().unwrap_or(head))
}

fn tagh_valid_hdr(buf: &[u8], pos: usize) -> bool {
    if pos + 6 > buf.len() {
        return false;
    }
    let t = u16::from_le_bytes([buf[pos], buf[pos + 1]]);
    let l = u16::from_le_bytes([buf[pos + 2], buf[pos + 3]]);
    let m = u16::from_le_bytes([buf[pos + 4], buf[pos + 5]]);
    t > 0 && t < 65535 && l > 0 && l <= 256 && l == m && pos + 6 + l as usize <= buf.len()
}

fn tagh_copy_ascii(src: &[u8], allow_space: bool) -> String {
    let mut o = String::new();
    for &c in src {
        if c == 0 {
            break;
        }
        if (allow_space && (32..=126).contains(&c)) || (!allow_space && (33..=126).contains(&c)) {
            o.push(c as char);
        }
    }
    o.trim().to_string()
}

/// 解析 TAGH0201 paramtag 内容 / 原始分区，返回出厂型号字符串。
pub fn parse_paramtag_model(buf: &[u8]) -> Option<String> {
    let magic = b"TAGH0201";
    let mut pos: Option<usize> = None;
    let mut i = 0usize;
    while i + 20 <= buf.len() {
        if &buf[i..i + 8] == magic {
            pos = Some(i + 20);
        }
        i += 1;
    }
    let mut cur = pos?;
    let mut model_alt = String::new();
    let mut model_2183 = String::new();
    let mut vendor = String::new();
    let mut sn = String::new();
    while cur + 6 <= buf.len() {
        if !tagh_valid_hdr(buf, cur) {
            let mut ok = false;
            for skip in 1..=3usize {
                if tagh_valid_hdr(buf, cur + skip) {
                    cur += skip;
                    ok = true;
                    break;
                }
            }
            if !ok {
                break;
            }
        }
        let tag = u16::from_le_bytes([buf[cur], buf[cur + 1]]);
        let vlen = u16::from_le_bytes([buf[cur + 2], buf[cur + 3]]) as usize;
        let val = &buf[cur + 6..cur + 6 + vlen];
        match tag {
            2183 => model_2183 = tagh_copy_ascii(val, true),
            516 | 32774 => model_alt = tagh_copy_ascii(val, true),
            2176 => vendor = tagh_copy_ascii(val, false),
            512 => sn = tagh_copy_ascii(val, false),
            _ => {}
        }
        cur += 6 + vlen;
    }
    if !model_alt.is_empty() {
        return Some(model_alt);
    }
    if !model_2183.is_empty() {
        // 创维子方案 2183 = 型号；ZTE 方案 2183 是 FirstUseDate/PSK，不能当型号。
        let sky = vendor.eq_ignore_ascii_case("SKYW")
            || sn.to_ascii_uppercase().starts_with("SKYW");
        if sky || vendor.is_empty() {
            return Some(model_2183);
        }
    }
    None
}

/// 从 parameter tags 分区读出厂型号（原厂 / ZWRT / PonWrt 都保留该分区）。
pub fn paramtag_model() -> Option<String> {
    let parts = mtd::discover().ok()?;
    let p = parts
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case("parameter tags"))
        .or_else(|| parts.iter().find(|p| p.offset == Some(0x4800000) && p.size == 0x400000))?;
    let buf = mtd::read_by_name(&p.name, 0, p.size as usize).ok()?;
    parse_paramtag_model(&buf)
}

/// Linux 设备名（device-tree model/compatible、/tmp/sysinfo/model）。
pub fn linux_model() -> Option<String> {
    for path in [
        "/proc/device-tree/model",
        "/sys/firmware/devicetree/base/model",
        "/tmp/sysinfo/model",
    ] {
        if let Ok(raw) = std::fs::read(path) {
            let s = String::from_utf8_lossy(&raw).to_string();
            if !model_token(&s).is_empty() {
                return Some(s.trim_matches('\0').trim().to_string());
            }
        }
    }
    for path in [
        "/proc/device-tree/compatible",
        "/sys/firmware/devicetree/base/compatible",
    ] {
        if let Ok(raw) = std::fs::read(path) {
            for entry in raw.split(|b| *b == 0) {
                if entry.is_empty() {
                    continue;
                }
                let s = String::from_utf8_lossy(entry).to_string();
                if s.contains(',') && !model_token(&s).is_empty() {
                    return Some(s);
                }
            }
        }
    }
    None
}

pub struct NameIdentity {
    pub model: String,
    pub source: &'static str,
}

/// 设备机型名：parameter tags 优先，失败再读 Linux 设备名；都失败返回 None。
pub fn identify_by_name() -> Option<NameIdentity> {
    if let Some(m) = paramtag_model() {
        if !model_token(&m).is_empty() {
            return Some(NameIdentity { model: m, source: "parameter tags" });
        }
    }
    if let Some(m) = linux_model() {
        if !model_token(&m).is_empty() {
            return Some(NameIdentity { model: m, source: "Linux 设备名" });
        }
    }
    None
}

/// The answer must be unique. No guess on ties.
pub fn detect(info: &SysInfo) -> Result<(&'static Profile, Vec<String>), String> {
    let erase = info.partitions.first().map(|(_, _, _, e)| *e).unwrap_or(0);
    let named = identify_by_name();

    // 1) 设备名识别：启用 model_names 的 profile（SKD848 等创维系列）只认设备名，
    //    兄弟机型分区结构完全一样也能区分。
    if let Some(id) = &named {
        let norm = model_token(&id.model);
        let matches: Vec<&'static Profile> = profiles::all()
            .iter()
            .map(|(_, p)| *p)
            .filter(|p| p.model_names.iter().any(|n| normalize_model(n) == norm))
            .collect();
        if matches.len() == 1 {
            let p = matches[0];
            let mut notes = vec![format!("设备型号 {}（来源：{}）", id.model.trim(), id.source)];
            if p.erase_bytes != erase || !signature_matches(p, info) {
                notes.push("分区结构与 profile 基线不一致，写入前请核对".to_string());
            }
            if !p.kernel_release.is_empty() && info.kernel != p.kernel_release {
                notes.push(format!(
                    "内核实测 {}，profile 基线 {}（工具只用 4.1 通用接口，不影响读写）",
                    info.kernel, p.kernel_release
                ));
            }
            return Ok((p, notes));
        }
        if matches.len() > 1 {
            return Err(format!("设备型号 {} 同时匹配多个 profile，无法消歧", id.model.trim()));
        }
    }

    // 2) 分区签名识别：仅用于尚未启用设备名识别的 profile（SG350H / G7615V1）。
    let candidates: Vec<&'static Profile> = profiles::all()
        .iter()
        .map(|(_, p)| *p)
        .filter(|p| p.model_names.is_empty())
        .filter(|p| p.erase_bytes == erase && signature_matches(p, info) && bootimagenum_present(p))
        .collect();

    if candidates.is_empty() {
        if let Some(id) = &named {
            return Err(format!(
                "设备型号 {}（来源：{}）未适配，当前工具仅支持只读备份",
                id.model.trim(), id.source
            ));
        }
        let hits: Vec<&'static Profile> = profiles::all()
            .iter()
            .map(|(_, p)| *p)
            .filter(|p| p.model_names.is_empty() && stage1_known(p))
            .collect();
        if hits.len() == 1 {
            return Ok((
                hits[0],
                vec![format!("分区签名未收录，已用 stage1 指纹识别（内核 {}）", info.kernel)],
            ));
        }
        return Err(format!(
            "无法识别机型：读不到设备型号（parameter tags / Linux 设备名），分区签名也无匹配（分区 {} 个，内核 {}）",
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

    /// 构造一个 TAGH0201 paramtag 缓冲区（含 2183 型号与 2176 vendor）。
    fn paramtag_buf(model: &str, vendor: &str) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"TAGH0201");
        b.extend_from_slice(&[0u8; 12]);
        for (tag, val) in [(2176u16, vendor), (2183u16, model)] {
            let v = val.as_bytes();
            b.extend_from_slice(&tag.to_le_bytes());
            b.extend_from_slice(&(v.len() as u16).to_le_bytes());
            b.extend_from_slice(&(v.len() as u16).to_le_bytes());
            b.extend_from_slice(v);
            while b.len() % 4 != 0 {
                b.push(0);
            }
        }
        b
    }

    #[test]
    fn paramtag_model_parses_skyworth_name() {
        let b = paramtag_buf("SK-D848", "SKYW");
        assert_eq!(parse_paramtag_model(&b).as_deref(), Some("SK-D848"));
        assert_eq!(model_token("SK-D848"), "SKD848");
        assert_eq!(model_token("SKD848 (ZX279131)"), "SKD848");
        assert_eq!(model_token("zte,skd848"), "SKD848");
        assert_eq!(model_token("SK-D849"), "SKD849");
    }

    #[test]
    fn paramtag_model_rejects_non_skyworth_2183() {
        let b = paramtag_buf("2023-05-11", "ZTEG");
        assert_eq!(parse_paramtag_model(&b), None);
    }

    #[test]
    fn model_names_gate_identifies_skd848_only() {
        let skd = crate::profiles::get("skd848").unwrap();
        assert!(skd.model_names.iter().any(|n| normalize_model(n) == model_token("SK-D848")));
        assert!(!skd.model_names.iter().any(|n| normalize_model(n) == model_token("SK-D849")));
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

    #[test]
    fn model_names_gate_identifies_skd849_only() {
        let skd = crate::profiles::get("skd849").unwrap();
        assert!(skd.model_names.iter().any(|n| normalize_model(n) == model_token("SK-D849")));
        assert!(skd.model_names.iter().any(|n| normalize_model(n) == model_token("SKD849 (ZX279131)")));
        assert!(!skd.model_names.iter().any(|n| normalize_model(n) == model_token("SK-D848")));
    }
}
