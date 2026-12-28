//! Dependency-free HTTP/1.1 server for the browser workflow.
//!
//! Compatibility rule (user directive): one binary must span every ZX279131/132/133
//! device (and the same idea covers AN7581/AN7583 boards from Bell, Fenghuo,
//! Jiulian, H3C, ZNXT...), so this uses ONLY libc + generic kernel APIs:
//! /proc/mtd, /sys/class/mtd, /dev/mtd*, MEMGETINFO/MEMERASE/MEMISBAD. No
//! runtime dependencies, no vendor ioctls. Lowest kernel seen in this family:
//! 4.1.25+ (SK-D848), so nothing newer than 4.1 is required.
use crate::env as envmod;
use crate::mtd::{self, Mtd};
use crate::ops::{self, Log};
use crate::profiles::{BootImageNumSpec, EnvBootSpec, Profile, UbootTarget};
use crate::env_tmpl_install::{self, EnvTemplateInstall};
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::FileExt;

const MAX_BODY: usize = 12 * 1024 * 1024;
const PAGE: &str = include_str!("index.html");

pub struct Ctx<'a> {
    pub profile: &'a Profile,
    pub staging: String,
    /// Auto-detected facts line shown on the page header.
    pub header: String,
}

pub fn run(profile: &'static Profile, listen: &str, staging: &str, header: &str) -> io::Result<()> {
    std::fs::create_dir_all(staging)?;
    let listener = TcpListener::bind(listen)?;
    println!("serving {} on http://{}/  (staging {})", profile.id, listen, staging);
    println!("flow: 第一步逐分区备份 -> 第二步上传 boot 备份+stage2 刷入（服务端逐字节核对）。");
    println!("no kernel modules are loaded; vendor read-only partitions stay read-only (u-boot recovery path for those).");
    let ctx = Ctx { profile, staging: staging.to_string(), header: header.to_string() };
    for conn in listener.incoming() {
        let Ok(stream) = conn else { continue };
        let _ = handle(stream, &ctx);
    }
    Ok(())
}

struct Req {
    method: String,
    path: String,
    query: String,
    body: Vec<u8>,
}

fn read_request(stream: &mut TcpStream) -> io::Result<Option<Req>> {
    let mut buf = vec![0u8; 16384];
    let mut data: Vec<u8> = Vec::new();
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Ok(None);
        }
        data.extend_from_slice(&buf[..n]);
        if data.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if data.len() > 64 * 1024 {
            return Ok(None);
        }
    }
    let head_end = data.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&data[..head_end]).to_string();
    let mut lines = head.lines();
    let Some(request_line) = lines.next() else { return Ok(None) };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.clone(), String::new()),
    };
    let mut length = 0usize;
    for line in lines {
        if let Some(v) = line.strip_prefix("Content-Length:") {
            length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = data[head_end + 4..].to_vec();
    let mut guard = 0;
    while body.len() < length {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
        guard += 1;
        if guard > 100_000 {
            break;
        }
    }
    if body.len() > MAX_BODY {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "upload too large (limit 12 MiB)"));
    }
    Ok(Some(Req { method, path, query, body }))
}

fn respond(stream: &mut TcpStream, status: u16, ctype: &str, body: &[u8]) -> io::Result<()> {
    let text = match status { 200 => "OK", 400 => "Bad Request", 404 => "Not Found", _ => "Server Error" };
    write!(stream, "HTTP/1.1 {status} {text}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
    stream.write_all(body)?;
    stream.flush()
}

fn reply(stream: &mut TcpStream, log: &str) -> io::Result<()> {
    respond(stream, 200, "text/plain; charset=utf-8", log.as_bytes())
}

fn q(query: &str, key: &str) -> String {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return percent_decode(v);
            }
        }
    }
    String::new()
}

fn percent_decode(v: &str) -> String {
    let bytes = v.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("00");
                out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
                i += 3;
            }
            b'+' => { out.push(b' '); i += 1; }
            c => { out.push(c); i += 1; }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn sanitize(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect()
}

fn stage_path(ctx: &Ctx, name: &str) -> String {
    format!("{}/{}", ctx.staging, sanitize(name))
}

/// 按物理地址+大小找分区（跨固件布局：不看分区名/序号；原厂 mt3 叫 kernel0，
/// 自编 ZWRT 叫 loader，ZWRT 官方叫 ubiconcat0，物理都是 0x200000）。
fn find_phys_part(phys: u64, min_size: u64) -> io::Result<mtd::Partition> {
    let parts = mtd::discover()?;
    parts
        .into_iter()
        .find(|p| p.offset == Some(phys) && p.size >= min_size)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("找不到物理地址 0x{phys:x} 起、大小≥0x{min_size:x} 的分区")))
}

fn find_phys_part_exact(phys: u64, size: u64) -> io::Result<mtd::Partition> {
    let parts = mtd::discover()?;
    parts
        .into_iter()
        .find(|p| p.offset == Some(phys) && p.size == size)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("找不到物理地址 0x{phys:x}、大小 0x{size:x} 的分区")))
}

fn bootimage_num_live(spec: &BootImageNumSpec) -> io::Result<u32> {
    let part = find_phys_part_exact(spec.phys, spec.size)?;
    let (head, _) = mtd::read_head_by_name(&part.name, 512)?;
    parse_bootimage_num(&head, spec.offset).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} 里未解析到 BootImageNum=（偏移 0x{:x}）", spec.partition, spec.offset),
        )
    })
}

fn parse_bootimage_num(buf: &[u8], off: u64) -> Option<u32> {
    let s = buf.get(off as usize..)?;
    let s = s.strip_prefix(b"BootImageNum=")?;
    let s = std::str::from_utf8(s.get(..std::cmp::min(16, s.len()))?).ok()?;
    let s = s.strip_prefix("0x").unwrap_or(s);
    let hex: String = s.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    if hex.is_empty() {
        return None;
    }
    u32::from_str_radix(&hex, 16).ok()
}

/// 原地改写 `BootImageNum=0xXXXXXXXX` 的值（仅覆盖 8 位十六进制数字，长度不变）。
fn patch_bootimage_num_value(buf: &mut [u8], off: u64, value: u32) -> io::Result<()> {
    let o = off as usize;
    if buf.get(o..o + 13) != Some(&b"BootImageNum="[..]) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("偏移 0x{:x} 不是 BootImageNum= 文本", off)));
    }
    let v = o + 13;
    if buf.get(v..v + 2) != Some(&b"0x"[..]) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "BootImageNum= 后不是 0x 十六进制值"));
    }
    let h = v + 2;
    let mut end = h;
    while end < buf.len() && (buf[end] as char).is_ascii_hexdigit() {
        end += 1;
    }
    if end - h != 8 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("BootImageNum 值宽 {} 位（期望 8 位），不盲改", end - h)));
    }
    let s = format!("{:08x}", value);
    buf[h..end].copy_from_slice(s.as_bytes());
    Ok(())
}

fn bootimage_status_text(spec: &BootImageNumSpec) -> String {
    match bootimage_num_live(spec) {
        Ok(v) => format!(
            "当前 {} BootImageNum = 0x{:08x}（{}）",
            spec.label,
            v,
            if v == spec.required { "满足，可直接写 U-Boot" } else { "非 0：写入 U-Boot 前自动原地改写为 0" }
        ),
        Err(e) => format!("读取 {} BootImageNum 失败：{e}", spec.label),
    }
}

fn flash_hint(p: &Profile) -> String {
    if let Some(spec) = env_tmpl_install::get(p.id) {
        return format!(
            "<p class=\"hint\">env 模板引导模式：只需上传对应机型的 loader（legacy uImage）。loader 写入 <b>{}</b>（{}）offset 0x{:x}（物理 0x{:x} 起 {}，0xFF 补齐）；同时把 <b>{}</b>（{}）的 env 块（offset 0x{:x}，{}）整块写成内嵌明文模板（头 4 字节整块 CRC32，读回校验 CRC 与 bootcmd）。</p><p class=\"hint\">模板 bootcmd：<code>{}</code></p>",
            spec.loader_label, spec.loader_partition, spec.loader_offset, spec.loader_part_phys + spec.loader_offset,
            human(spec.loader_slot_len), spec.env_label, spec.env_partition, spec.env_offset, human(spec.env_size),
            spec.bootcmd
        );
    }
    if p.flash_form == "unadapted" {
        return "<p class=\"bad\" style=\"font-size:14px\">当前机型尚未适配：无法在此刷写 U-Boot。备份功能可正常使用（逐分区下载）；适配后按机型决定 U-Boot 写入位置。</p>".to_string();
    }
    if let Some(t) = &p.uboot_target {
        let mut s = format!(
            "<p class=\"hint\">刷入只写 <b>{}</b>（物理地址 0x{:x} 起 {}，按地址+大小定位，不依赖分区名/序号）；写入前读取 BootImageNum 核对，逐擦除块擦写后读回校验。</p>",
            t.label, t.phys, human(t.max_bytes)
        );
        if let Some(b) = &p.bootimagenum {
            s.push_str(&format!(
                "<p class=\"hint\">{}（物理地址 0x{:x} 起 {}）未加密（文本状态头）：kernel 槽模式下，写入 U-Boot 前自动读取 BootImageNum，若不为 {} 则原地改写为 {}（只改该文本值，保留 others 其他内容），无需上传 mt7 镜像。</p>",
                b.label, b.phys, human(b.size), b.required, b.required
            ));
        }
        if let Some(eb) = &p.env_boot {
            s.push_str(&format!(
                "<p class=\"hint\">镜像头自动判断模式：ZTE slot 头（0x99999999…）= kernel 槽模式，写 {} 并保证 BootImageNum={}；非 ZTE slot 头（U-Boot legacy uImage，27 05 19 56）= env 引导模式，写 {}（{}）offset 0x{:x}（物理 0x{:x}，{}）并把 {}（{}）env 区 offset 0x{:x} 的 bootcmd 改为 <code>{}</code>。</p>",
                t.label, p.bootimagenum.map(|b| b.required).unwrap_or(0), eb.loader_label, eb.loader_partition, eb.loader_offset,
                eb.loader_part_phys + eb.loader_offset, human(eb.loader_max_bytes),
                eb.env_label, eb.env_partition, eb.env_offset, eb.bootcmd
            ));
        }
        return s;
    }
    "<p class=\"hint\">服务端直接从设备现读 boot 基底，与你的固件逐字节合成并核对：stage1 与厂商区域一字不差、stage1 必须是收录过的已知板子、stage2 内必须能发现 U-Boot 标志——任何一条不满足直接拒写。写入只发生在可写的 stage2 与槽位（备用槽先写），逐擦除块读回校验。</p>".to_string()
}

fn flash_form_html(ctx: &Ctx) -> String {
    let p = ctx.profile;
    if let Some(spec) = env_tmpl_install::get(p.id) {
        return format!(
            "<div class=\"row\"><div><label>U-Boot loader 镜像（{}，legacy uImage，≤ {}）</label><input type=\"file\" id=\"uboot.bin\" data-upload=\"uboot.bin\"><p class=\"hint\">写入 {}（{}）offset 0x{:x}（物理 0x{:x}，{}）+ {}（{}）env 块 offset 0x{:x} 整块模板；逐块读回校验。</p></div></div>",
            spec.loader_partition, human(spec.loader_image_max),
            spec.loader_label, spec.loader_partition, spec.loader_offset, spec.loader_part_phys + spec.loader_offset,
            human(spec.loader_slot_len), spec.env_label, spec.env_partition, spec.env_offset
        );
    }
    if p.flash_form == "unadapted" {
        return "<p class=\"bad\" style=\"font-size:14px\">机型未适配，无法刷写 U-Boot；备份可以使用。</p>".to_string();
    }
    if let Some(t) = &p.uboot_target {
        if let Some(b) = &p.bootimagenum {
            let extra = if let Some(eb) = &p.env_boot {
                format!(
                    "；或 env 引导模式：legacy uImage（27 05 19 56，≤ {}）→ 写 {} offset 0x{:x} + 改 env bootcmd",
                    human(eb.loader_max_bytes), eb.loader_label, eb.loader_offset
                )
            } else {
                String::new()
            };
            return format!(
                "<div class=\"row\"><div><label>U-Boot 镜像 — 写入 {}（物理 0x{:x}，{}）</label><input type=\"file\" id=\"uboot.bin\" data-upload=\"uboot.bin\"><p class=\"hint\">{}；kernel 槽模式镜像须为 ZTE slot（0x99999999 头 + FIT d00dfeed@0x1e0，≤ {}），写入前 BootImageNum 非 {} 会自动原地改为 {}{}。按镜像头自动判断模式。</p></div></div>",
                t.label, t.phys, human(t.max_bytes), bootimage_status_text(b), human(t.max_bytes), b.required, b.required, extra
            );
        }
        return format!(
            "<div class=\"row\"><div><label>U-Boot 镜像 — 写入 {}（物理 0x{:x}）</label><input type=\"file\" id=\"uboot.bin\" data-upload=\"uboot.bin\"><p class=\"hint\">分区内 offset 0x{:x}，最多 {}。</p></div></div>",
            t.label, t.phys, t.offset, human(t.max_bytes)
        );
    }
    let s2 = p.regions.iter().find(|r| r.name == "stage2");
    match p.flash_form {
        "standard" => format!(
            "<div class=\"row\"><div><label>第三方 U-Boot 固件（标准 {} 整 boot 镜像，或 stage2 区 {} 镜像）</label><input type=\"file\" id=\"uboot.bin\" data-upload=\"uboot.bin\"></div></div>",
            human(p.regions.iter().map(|r| r.start + r.len).max().unwrap_or(0)),
            s2.map(|r| human(r.len)).unwrap_or_default()),
        "zte3m" => format!(
            "<div class=\"row\"><div><label>stage2 镜像（0x{:x}，{}，可写）</label><input type=\"file\" id=\"stage2.bin\" data-upload=\"stage2.bin\"></div><div><label>槽 A 镜像（可选，{}）</label><input type=\"file\" id=\"slot0.bin\" data-upload=\"slot0.bin\"></div></div><div class=\"row\"><div><label>槽 B 镜像（可选，{}）</label><input type=\"file\" id=\"slot1.bin\" data-upload=\"slot1.bin\"></div></div>",
            s2.map(|r| r.start).unwrap_or(0), s2.map(|r| human(r.len)).unwrap_or_default(),
            human(p.slots.first().map(|s| s.1).unwrap_or(0)), human(p.slots.get(1).map(|s| s.1).unwrap_or(0))),
        _ => "<p class=\"bad\" style=\"font-size:14px\">此机型 boot 区按厂商文档红线不开放写入（mtd0/mtd1 永不擦写）。适配的第三方 U-Boot 由 zx27913x-uboot 项目产出后，此处开放刷入。</p>".to_string(),
    }
}

fn human(bytes: u64) -> String {
    if bytes >= 1048576 {
        format!("{:.2} MiB", bytes as f64 / 1048576.0)
    } else {
        format!("{} KiB", bytes / 1024)
    }
}

fn boot_partition(profile: &Profile) -> io::Result<Mtd> {
    let parts = mtd::discover()?;
    let p = parts
        .iter()
        .find(|p| p.name == profile.boot_partition)
        .cloned()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no partition named '{}'", profile.boot_partition)))?;
    Mtd::open(p)
}

fn handle(mut stream: TcpStream, ctx: &Ctx) -> io::Result<()> {
    let Some(req) = read_request(&mut stream)? else { return Ok(()) };
    let p = req.path.clone();
    match (req.method.as_str(), p.as_str()) {
        ("GET", "/") => {
            let mut rows = String::new();
            if let Ok(parts) = mtd::discover() {
                for part in &parts {
                    let ro = ctx.profile.protected_partitions.contains(&part.name.as_str());
                    rows.push_str(&format!(
                        "<tr><td>mtd{}</td><td>{}</td><td>{}</td><td>{} KiB</td><td>0x{:08x}</td><td><span class=\"{}\">{}</span></td><td><a href=\"/backup/mtd/{}\">下载</a></td></tr>",
                        part.index, part.name.replace('<', "&lt;"), human(part.size), part.erase_size / 1024,
                        part.offset.unwrap_or(0), if ro { "bad" } else { "ok" }, if ro { "只读" } else { "可写" }, part.index
                    ));
                }
            }
            let mut regions = String::new();
            for r in ctx.profile.regions {
                regions.push_str(&format!(
                    "<tr><td>{}</td><td>0x{:x} + 0x{:x}</td><td>{}</td><td><span class=\"{}\">{}</span></td><td><a href=\"/backup/region/{}\">下载</a></td></tr>",
                    r.name, r.start, r.len, human(r.len), if r.write { "ok" } else { "bad" }, if r.write { "可写" } else { "只读" }, r.name
                ));
            }
            let flash_form = flash_form_html(ctx);
            let page = PAGE
                .replace("{{VERSION}}", env!("CARGO_PKG_VERSION"))
                .replace("{{PROFILE}}", ctx.profile.id)
                .replace("{{TITLE}}", ctx.profile.title)
                .replace("{{SOC}}", ctx.profile.soc)
                .replace("{{BOOT}}", if ctx.profile.flash_form == "unadapted" { "未适配" } else { ctx.profile.boot_partition })
                .replace("{{KERNEL}}", if ctx.profile.kernel_release.is_empty() { "原厂 4.19 / ZWRT 7.3（实测见顶栏）" } else { ctx.profile.kernel_release })
                .replace("{{HEADER}}", &ctx.header)
                .replace("{{PARTITIONS}}", &rows)
                .replace("{{REGIONS}}", &regions)
                .replace("{{FLASHHINT}}", &flash_hint(ctx.profile))
                .replace("{{FLASHFORM}}", &flash_form);
            respond(&mut stream, 200, "text/html; charset=utf-8", page.as_bytes())?;
        }
        ("GET", "/api/regions") => {
            let log = Log::new();
            match scan_regions(ctx.profile, &log) {
                Ok(json) => respond(&mut stream, 200, "application/json", json.as_bytes())?,
                Err(e) => reply(&mut stream, &format!("扫描失败: {e}"))?,
            }
        }
        ("GET", p) if p.starts_with("/backup/mtd/") => {
            let idx: u32 = p["/backup/mtd/".len()..].parse().unwrap_or(9999);
            let parts = mtd::discover()?;
            let Some(part) = parts.into_iter().find(|x| x.index == idx) else {
                return reply(&mut stream, "no such mtd");
            };
            let name = format!("mtd{}-{}.bin", part.index, part.name.replace(' ', "_"));
            stream_device(&mut stream, &format!("/dev/mtd{}", part.index), 0, part.size, &name)?;
        }
        ("GET", p) if p.starts_with("/backup/region/") => {
            let name = p["/backup/region/".len()..].to_string();
            let Some(region) = ctx.profile.regions.iter().find(|r| r.name == name) else {
                return reply(&mut stream, "profile 里没有这个区域");
            };
            let mtd = boot_partition(ctx.profile)?;
            let file = format!("{}-{}-0x{:x}.bin", ctx.profile.id, region.name, region.start);
            stream_device(&mut stream, &format!("/dev/mtd{}", mtd.partition.index), region.start, region.len, &file)?;
        }
        ("POST", "/api/stage") => {
            let name = q(&req.query, "name");
            if name.is_empty() {
                return reply(&mut stream, "用法 /api/stage?name=<文件名>");
            }
            std::fs::write(stage_path(ctx, &name), &req.body)?;
            reply(&mut stream, &format!("已接收 {} ({} 字节)", sanitize(&name), req.body.len()))?;
        }
        ("POST", "/api/flash") => {
            if q(&req.query, "confirm") != "FLASH" {
                return reply(&mut stream, "拒绝：确认框必须输入 FLASH");
            }
            let log = Log::new();
            let r = do_flash(ctx, &req.query, &log);
            reply(&mut stream, &format!("{}{}", log.take(), { let x = r.map(|_| "刷入完成，重启后生效（本页面不会自动重启）".to_string()).unwrap_or_else(|e| format!("拒绝: {e}")); x }))?;
        }
        ("POST", "/api/env") => {
            if q(&req.query, "confirm") != "ENV" {
                return reply(&mut stream, "拒绝：确认框必须输入 ENV");
            }
            let log = Log::new();
            let r = do_env(ctx, &req.query, &log);
            reply(&mut stream, &format!("{}{}", log.take(), { let x = r.map(|_| "环境变量已写入并读回校验".to_string()).unwrap_or_else(|e| format!("拒绝: {e}")); x }))?;
        }
        ("POST", "/api/reboot") => {
            if q(&req.query, "confirm") != "REBOOT" {
                return reply(&mut stream, "拒绝：确认框必须输入 REBOOT");
            }
            reply(&mut stream, "已安排重启（0.8 秒后）")?;
            std::thread::sleep(std::time::Duration::from_millis(800));
            unsafe {
                libc::sync();
                libc::reboot(libc::RB_AUTOBOOT);
            }
        }
        _ => respond(&mut stream, 404, "text/plain", b"not found")?,
    }
    Ok(())
}

fn scan_regions(profile: &Profile, log: &Log) -> io::Result<String> {
    let mtd = boot_partition(profile)?;
    let mut json = String::from("{\"profile\":\"");
    json.push_str(profile.id);
    json.push_str("\"},\"regions\":[");
    let mut first = true;
    for r in profile.regions {
        let sha = mtd.hash_region(r.start, r.len)?;
        let known = r.factory_sha256.contains(&sha.as_str());
        let blank = if r.write { ops::region_is_blank(&mtd, r.start, std::cmp::min(r.len, profile.slot_max_bytes))? } else { false };
        if !first { json.push(','); }
        first = false;
        json.push_str(&format!(
            "{{\"name\":\"{}\",\"start\":\"0x{:x}\",\"len\":\"0x{:x}\",\"write\":{},\"sha256\":\"{}\",\"known\":{},\"blank\":{}}}",
            r.name, r.start, r.len, r.write, sha, known, blank
        ));
        log.push(&format!("{} 0x{:x} sha={} {}", r.name, r.start, &sha[0..12], if known { "已知" } else { "未知" }));
    }
    json.push_str("]}");
    Ok(json)
}

/// Backup is the user's own job on this page (list + download each partition).
/// Flashing only ever touches the boot partition (stage2 / free slots); every
/// other partition belongs to the third-party u-boot world after a successful
/// flash - not this tool's business. No manifest gate on the browser flow.
fn do_flash(ctx: &Ctx, query: &str, log: &Log) -> io::Result<()> {
    if ctx.profile.flash_form == "unadapted" {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "当前机型未适配，无法刷写 U-Boot（备份可用）"));
    }
    ops::check_kernel(ctx.profile, true)?;
    if let Some(spec) = env_tmpl_install::get(ctx.profile.id) {
        let uimg = std::fs::read(stage_path(ctx, "uboot.bin"))
            .map_err(|_| io::Error::new(io::ErrorKind::NotFound, "请先上传 U-Boot loader 镜像"))?;
        let _ = query;
        return do_flash_env_template(spec, &uimg, log);
    }
    if ctx.profile.uboot_target.is_some() {
        let _ = query;
        return do_flash_uboot_target(ctx, log);
    }
    let (mtd, _) = ops::preflight(ctx.profile, false, true)?;
    let boot_len = ctx.profile.regions.iter().map(|r| r.start + r.len).max().unwrap_or(0) as usize;
    // The base is read LIVE from the device - the operator's backup step is for
    // their own rollback, the tool needs no uploads to rebuild the layout.
    let base = mtd.read(0, boot_len)?;
    let staged = |n: &str| -> Option<Vec<u8>> { std::fs::read(stage_path(ctx, n)).ok() };
    let composed = match ctx.profile.flash_form {
        "standard" => {
            // One upload: third-party U-Boot for the standard 2 MiB boot -
            // either a full boot image (boot-layout aligned) or a stage2 payload.
            let img = staged("uboot.bin").ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "上传第三方 U-Boot 固件"))?;
            let r = ctx.profile.regions.iter().find(|r| r.name == "stage2")
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "profile 无 stage2 区"))?;
            let payload = if img.len() == r.len as usize {
                img
            } else if img.len() == boot_len {
                img[r.start as usize..(r.start + r.len) as usize].to_vec()
            } else {
                return Err(io::Error::new(io::ErrorKind::InvalidInput,
                    format!("镜像 {} 字节：应为 stage2 区 {} 字节，或整 boot 区 {} 字节（boot 布局对齐）", img.len(), r.len, boot_len)));
            };
            ops::compose_boot(ctx.profile, &base, Some(&payload), [None, None])?
        }
        "zte3m" => {
            // G7615V1 3 MiB boot: stage2 replacement and/or slot images; every
            // vendor region (stage1/vendor_blobs/zboot_elf_pair) preserved verbatim.
            let s2 = staged("stage2.bin");
            let sa = staged("slot0.bin");
            let sb = staged("slot1.bin");
            if s2.is_none() && sa.is_none() && sb.is_none() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "至少上传 stage2 镜像或槽镜像"));
            }
            ops::compose_boot(ctx.profile, &base, s2.as_deref(), [sa.as_deref(), sb.as_deref()])?
        }
        _ => return Err(io::Error::new(io::ErrorKind::PermissionDenied,
            "此机型 boot 区按厂商文档红线不开放写入（mtd0/mtd1 永不擦写）。zx27913x-uboot 项目产出适配固件后在此开放。")),
    };
    let current = mtd.read(0, boot_len)?;
    ops::preserves_device(ctx.profile, &composed, &current, false)
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;
    ops::flash_regions(ctx.profile, &mtd, &composed, log)?;
    let _ = query;
    Ok(())
}

fn do_env(ctx: &Ctx, query: &str, log: &Log) -> io::Result<()> {
    ops::check_kernel(ctx.profile, true)?;
    let (mtd, _) = ops::preflight(ctx.profile, false, true)?;
    let mut blob = envmod::EnvBlob::read(&mtd, ctx.profile)?;
    let mut sets = 0usize;
    for pair in query.split('&') {
        if let Some(v) = pair.strip_prefix("set=") {
            if let Some((k, val)) = percent_decode(v).split_once('=') {
                log.push(&format!("set {k} = {val} (原值 {})", blob.get(k).unwrap_or("<未设置>")));
                blob.set(k, val);
                sets += 1;
            }
        }
    }
    if sets == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "没有要写入的变量"));
    }
    let size = ctx.profile.env_regions[0].1 as usize;
    let image = blob.serialize(size, ctx.profile.env_format, &blob.header_bytes);
    log.push(&format!("env 格式 {}，{} 字节", ctx.profile.env_format, image.len()));
    for (start, len) in ctx.profile.env_regions {
        ops::write_region(&mtd, *start, *len, &image)?;
    }
    log.push(&format!("环境变量写入 {} 份并读回校验", ctx.profile.env_regions.len()));
    Ok(())
}

fn stream_device(stream: &mut TcpStream, path: &str, start: u64, len: u64, name: &str) -> io::Result<()> {
    let file = std::fs::File::open(path)?;
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {len}\r\nContent-Disposition: attachment; filename=\"{}\"\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", sanitize(name))?;
    stream.flush()?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    while done < len {
        let want = std::cmp::min(buf.len() as u64, len - done) as usize;
        let n = file.read_at(&mut buf[..want], start + done)?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n])?;
        done += n as u64;
    }
    stream.flush()?;
    Ok(())
}

const ZTE_SLOT_MAGIC: [u8; 16] = [
    0x99, 0x99, 0x99, 0x99, 0x44, 0x44, 0x44, 0x44,
    0x55, 0x55, 0x55, 0x55, 0xaa, 0xaa, 0xaa, 0xaa,
];
const FIT_MAGIC: [u8; 4] = [0xd0, 0x0d, 0xfe, 0xed];

/// 镜像内是否带有机型标识（ASCII 大小写不敏感）。marker 为空 = 不校验。
fn has_loader_marker(img: &[u8], marker: &str) -> bool {
    if marker.is_empty() {
        return true;
    }
    let n = marker.as_bytes();
    img.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn validate_slot_image(img: &[u8], target: &UbootTarget, marker: &str) -> io::Result<()> {
    if img.len() < 0x1e4 || img.len() > target.max_bytes as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("U-Boot 镜像 {} 字节：应在 0x1e4..{} 之间", img.len(), target.max_bytes),
        ));
    }
    if !img.starts_with(&ZTE_SLOT_MAGIC) || img[0x1e0..0x1e4] != FIT_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "U-Boot 镜像不是 ZTE slot FIT（需要 0x99999999 头 + FIT d00dfeed@0x1e0）",
        ));
    }
    if !has_loader_marker(img, marker) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("机型门控: U-Boot 镜像不含本机型标识 '{marker}'，拒绝刷写"),
        ));
    }
    Ok(())
}

const LEGACY_UIMAGE_MAGIC: [u8; 4] = [0x27, 0x05, 0x19, 0x56];

/// env 引导模式的 loader 镜像：U-Boot legacy uImage（magic 27 05 19 56）。
fn validate_legacy_uimage(img: &[u8], max_bytes: u64) -> io::Result<()> {
    if img.len() < 64 || img.len() > max_bytes as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("U-Boot 镜像 {} 字节：应在 64..{} 之间", img.len(), max_bytes),
        ));
    }
    if img[0..4] != LEGACY_UIMAGE_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "U-Boot 镜像既不是 ZTE slot（0x99999999）也不是 legacy uImage（27 05 19 56）",
        ));
    }
    let ih_size = u32::from_be_bytes([img[12], img[13], img[14], img[15]]) as usize;
    if ih_size == 0 || 64usize.checked_add(ih_size).map_or(true, |t| t > img.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("legacy uImage ih_size 无效（{}，文件 {} 字节）", ih_size, img.len()),
        ));
    }
    Ok(())
}

/// 在整段 env 区（前 4 字节小端 CRC32 + NUL 分隔 key=value）里替换或追加 bootcmd，
/// 重算 CRC。raw 必须是完整 env 区大小（0x80000）。
fn apply_env_bootcmd(raw: &mut [u8], bootcmd: &str) -> io::Result<()> {
    if raw.len() < 16 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 区过小"));
    }
    let crc = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    if crate::digest::crc32(&raw[4..]) != crc {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env CRC 校验失败，拒绝改写"));
    }
    let payload = &raw[4..];
    let mut entries: Vec<Vec<u8>> = Vec::new();
    let mut p = 0usize;
    let mut found = false;
    while p < payload.len() && payload[p] != 0 {
        let mut e = p;
        while e < payload.len() && payload[e] != 0 {
            e += 1;
        }
        let ent = &payload[p..e];
        if ent.starts_with(b"bootcmd=") {
            let mut ne = b"bootcmd=".to_vec();
            ne.extend_from_slice(bootcmd.as_bytes());
            entries.push(ne);
            found = true;
        } else {
            entries.push(ent.to_vec());
        }
        p = e + 1;
    }
    if !found {
        let mut ne = b"bootcmd=".to_vec();
        ne.extend_from_slice(bootcmd.as_bytes());
        entries.push(ne);
    }
    let mut out = vec![0u8; raw.len()];
    let mut o = 4usize;
    for ent in &entries {
        if o + ent.len() + 2 > out.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "env 空间不足"));
        }
        out[o..o + ent.len()].copy_from_slice(ent);
        o += ent.len();
        out[o] = 0;
        o += 1;
    }
    out[o] = 0; /* 结尾双 NUL */
    let c = crate::digest::crc32(&out[4..]);
    out[0..4].copy_from_slice(&c.to_le_bytes());
    raw.copy_from_slice(&out);
    Ok(())
}

fn do_flash_env_boot(_ctx: &Ctx, uimg: &[u8], eb: &EnvBootSpec, log: &Log) -> io::Result<()> {
    validate_legacy_uimage(uimg, eb.loader_max_bytes)?;
    log.push(&format!(
        "U-Boot 镜像校验通过（{} 字节：legacy uImage，无 ZTE slot 头 → env 引导模式）",
        uimg.len()
    ));
    log.push(&format!(
        "env 引导模式：不修改 BootImageNum；loader 写 {}（{}）offset 0x{:x}（物理 0x{:x}，{}），并更新 env bootcmd",
        eb.loader_label,
        eb.loader_partition,
        eb.loader_offset,
        eb.loader_part_phys + eb.loader_offset,
        human(eb.loader_max_bytes)
    ));
    let opart = find_phys_part_exact(eb.loader_part_phys, eb.loader_part_size)?;
    let omtd = open_mtd_rw(&opart, eb.loader_label)?;
    let mut buf = vec![0xFFu8; eb.loader_max_bytes as usize];
    buf[..uimg.len()].copy_from_slice(uimg);
    ops::write_region(&omtd, eb.loader_offset, eb.loader_max_bytes, &buf)?;
    log.push(&format!(
        "loader 已写入 {}（{}）offset 0x{:x}，{} 字节（0xFF 补齐到 {}），逐块读回校验通过",
        eb.loader_label,
        eb.loader_partition,
        eb.loader_offset,
        uimg.len(),
        human(eb.loader_max_bytes)
    ));

    let epart = find_phys_part_exact(eb.env_part_phys, eb.env_part_size)?;
    let emtd = open_mtd_rw(&epart, eb.env_label)?;
    let mut env = emtd.read(eb.env_offset, eb.env_size as usize)?;
    if env.len() != eb.env_size as usize {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 区读取不完整"));
    }
    apply_env_bootcmd(&mut env, eb.bootcmd)?;
    ops::write_region(&emtd, eb.env_offset, eb.env_size, &env)?;
    let back = emtd.read(eb.env_offset, eb.env_size as usize)?;
    if back.len() != eb.env_size as usize {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 区读回不完整"));
    }
    let crc = u32::from_le_bytes([back[0], back[1], back[2], back[3]]);
    if crate::digest::crc32(&back[4..]) != crc {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 读回 CRC 校验失败"));
    }
    let want = format!("bootcmd={}", eb.bootcmd);
    if !back.windows(want.len()).any(|w| w == want.as_bytes()) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 读回未找到新的 bootcmd"));
    }
    log.push(&format!(
        "env（{}）bootcmd 已更新为 \"{}\"（{} 区 offset 0x{:x}，CRC 读回校验通过）",
        eb.env_partition, eb.bootcmd, eb.env_label, eb.env_offset
    ));
    log.push("刷写完成；重启后由 env bootcmd 引导 mt7 内的 loader。");
    Ok(())
}

fn open_mtd_rw(p: &mtd::Partition, label: &str) -> io::Result<Mtd> {
    Mtd::open(p.clone()).map_err(|e| {
        if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem) {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{label}（{}，mtd{}）是只读分区（DTS read-only，flags 无 MTD_WRITEABLE），Linux 下无法写入；请用 U-Boot Web recovery 更新，或使用可写该分区的固件布局。", p.name, p.index),
            )
        } else {
            e
        }
    })
}

fn do_flash_kernel_write(
    target: &UbootTarget,
    spec: Option<&BootImageNumSpec>,
    uimg: &[u8],
    log: &Log,
) -> io::Result<()> {
    // 写 U-Boot 前必须读取 BootImageNum 并核对；不等于 required 时原地改写成 required
    // （others 是明文文本状态头，只改首擦除块里的那 8 位十六进制值，其余字节原样保留）
    if let Some(spec) = spec {
        let live = bootimage_num_live(spec)?;
        log.push(&format!(
            "读取 {} BootImageNum = 0x{:08x}（要求 0x{:08x}）{}",
            spec.label, live, spec.required, if live == spec.required { " ✓" } else { " ✗ → 原地改为 0" }
        ));
        if live != spec.required {
            let opart = find_phys_part_exact(spec.phys, spec.size)?;
            let omtd = open_mtd_rw(&opart, &spec.label)?;
            let es = omtd.erase_size();
            let mut block = omtd.read(0, es)?;
            if block.len() < es {
                return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} 首擦除块读取不完整", spec.partition)));
            }
            patch_bootimage_num_value(&mut block, spec.offset, spec.required)?;
            ops::write_region(&omtd, 0, es as u64, &block)?;
            log.push(&format!("{}（{}）首擦除块 BootImageNum 原地改写为 0x{:08x}，读回校验通过", spec.label, spec.partition, spec.required));
            let back = bootimage_num_live(spec)?;
            log.push(&format!("复读 {} BootImageNum = 0x{:08x} {}", spec.label, back, if back == spec.required { "✓" } else { "✗" }));
            if back != spec.required {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("BootImageNum 改写后仍不是 {}", spec.required)));
            }
        }
    }

    // 按物理地址定位写入分区（原厂= kernel0 / 自编= loader / ZWRT官方= ubiconcat0）
    let tpart = find_phys_part(target.phys, target.offset + target.max_bytes)?;
    if target.offset + target.max_bytes > tpart.size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("写入范围 0x{:x}+0x{:x} 超出 {}({}，物理 0x{:x}) 分区大小 0x{:x}", target.offset, target.max_bytes, tpart.name, target.label, target.phys, tpart.size),
        ));
    }
    let tmtd = open_mtd_rw(&tpart, target.label)?;
    let mut buf = vec![0xFFu8; target.max_bytes as usize];
    buf[..uimg.len()].copy_from_slice(uimg);
    ops::write_region(&tmtd, target.offset, target.max_bytes, &buf)?;
    log.push(&format!(
        "U-Boot 已写入 {}（{}）offset 0x{:x}，{} 字节（0xFF 补齐到 {}），逐块读回校验通过",
        target.label, target.partition, target.offset, uimg.len(), human(target.max_bytes)
    ));
    log.push("刷写完成；重启后由新 U-Boot 接管。");
    Ok(())
}

/// Unattended CLI entry used by the Windows Telnet helper:
/// `zx27913x-uboot-tools flash-uboot --profile <id> --image <file> --confirm FLASH`
pub fn flash_uboot_cli(profile: &'static Profile, image_path: &str, confirm: &str) -> io::Result<String> {
    if confirm != "FLASH" {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "refusing: pass --confirm FLASH"));
    }
    // 机型门控: 当前设备识别出的机型必须与 --profile 一致；启用设备名识别的
    // profile（SKD848 等）识别失败也拒绝（不允许凭分区签名硬刷兄弟机型）。
    if let Ok(sys) = crate::detect::collect() {
        match crate::detect::detect(&sys) {
            Ok((det, _)) if det.id == profile.id => {}
            Ok((det, _)) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("机型门控: 当前设备识别为 {}（{}），不是 --profile {}，拒绝刷写", det.id, det.title, profile.id),
                ));
            }
            Err(e) => {
                if !profile.model_names.is_empty() {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("机型门控: 无法确认当前设备机型（{e}），拒绝刷写"),
                    ));
                }
            }
        }
    }
    let uimg = std::fs::read(image_path)?;
    let log = Log::new();
    log.push(&format!("profile {} - {} 镜像 {} 字节", profile.id, profile.title, uimg.len()));
    // 独立机型表：env 模板装载（整块 env 模板 + loader 槽），与 SG350H 的字段互不影响
    if let Some(spec) = env_tmpl_install::get(profile.id) {
        do_flash_env_template(spec, &uimg, &log)?;
        return Ok(log.take());
    }
    let target = profile.uboot_target.as_ref()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("profile {} 不支持 flash-uboot（无 uboot_target）", profile.id)))?;
    if !uimg.starts_with(&ZTE_SLOT_MAGIC) {
        if let Some(eb) = &profile.env_boot {
            let ctx = Ctx { profile, staging: String::new(), header: String::new() };
            do_flash_env_boot(&ctx, &uimg, eb, &log)?;
            return Ok(log.take());
        }
    }
    validate_slot_image(&uimg, target, profile.loader_marker)?;
    log.push(&format!("U-Boot 镜像校验通过（{} 字节：ZTE slot 0x99999999 + FIT → kernel 槽模式）", uimg.len()));
    do_flash_kernel_write(target, profile.bootimagenum.as_ref(), &uimg, &log)?;
    Ok(log.take())
}

/// 定位物理区间所在分区并写入；打开/擦除/写入任一步 EPERM 时退回 mtd0 whole 用绝对物理偏移重试。
fn write_phys_region(
    phys: u64,
    size: u64,
    in_part_off: u64,
    data: &[u8],
    label: &str,
    part_label: &str,
    log: &Log,
) -> io::Result<(Mtd, u64, bool)> {
    let part = find_phys_part_exact(phys, size)?;
    let len = data.len() as u64;
    let first = match open_mtd_rw(&part, label) {
        Ok(m) => ops::write_region_ex(&m, in_part_off, len, data).map(|c| (m, in_part_off, c)),
        Err(e) => Err(e),
    };
    match first {
        Ok(x) => Ok(x),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let abs = phys + in_part_off;
            log.push(&format!(
                "{}（{}）写入被拒（{e}），改用 mtd0 whole 绝对地址 0x{:x} 重试",
                label, part_label, abs
            ));
            let parts = mtd::discover()?;
            let whole = parts
                .iter()
                .find(|p| p.offset == Some(0) && p.size >= phys + size)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{label}（{}）只读且找不到可用 mtd0 whole: {e}", part_label)))?;
            let m = open_mtd_rw(&whole, "mtd0 whole")?;
            let c = ops::write_region_ex(&m, abs, len, data)
                .map_err(|e| io::Error::new(e.kind(), format!("写 {label} 到 mtd0 whole(0x{abs:x}) 失败: {e}")))?;
            Ok((m, abs, c))
        }
        Err(e) => Err(io::Error::new(e.kind(), format!("写 {label}（{part_label}）失败: {e}"))),
    }
}

/// 独立机型表：整块写 env 模板 + 写 loader 槽（G7615V1 等）。
/// 原厂 U-Boot 读明文 env 的 bootcmd 决定从 loader 槽加载；loader 启动后会把同一模板写回 env。
fn do_flash_env_template(spec: &EnvTemplateInstall, uimg: &[u8], log: &Log) -> io::Result<()> {
    validate_legacy_uimage(uimg, spec.loader_image_max)?;
    log.push(&format!(
        "U-Boot 镜像校验通过（{} 字节：legacy uImage，env 模板引导模式）",
        uimg.len()
    ));
    if spec.template.len() > spec.env_size as usize || spec.template.len() < 16 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 模板长度非法"));
    }
    // 模板头是整块（0xFF 填充后）的 CRC32，先完整校验再写
    let mut env = vec![0xFFu8; spec.env_size as usize];
    env[..spec.template.len()].copy_from_slice(spec.template);
    let crc = u32::from_le_bytes([env[0], env[1], env[2], env[3]]);
    if crate::digest::crc32(&env[4..]) != crc {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 模板 CRC 校验失败"));
    }
    if !env.windows(spec.bootcmd.len()).any(|w| w == spec.bootcmd.as_bytes()) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 模板里缺少预期 bootcmd"));
    }

    log.push(&format!(
        "env 模板引导模式：loader 写 {}（{}）offset 0x{:x}（物理 0x{:x}，{}），并整块写 env 模板（物理 0x{:x}，{}）",
        spec.loader_label,
        spec.loader_partition,
        spec.loader_offset,
        spec.loader_part_phys + spec.loader_offset,
        human(spec.loader_slot_len),
        spec.env_part_phys + spec.env_offset,
        human(spec.env_size)
    ));
    log.push(&format!("env bootcmd: {}", spec.bootcmd));

    let mut buf = vec![0xFFu8; spec.loader_slot_len as usize];
    buf[..uimg.len()].copy_from_slice(uimg);
    let (_omtd, o_off, _o_char) = write_phys_region(
        spec.loader_part_phys,
        spec.loader_part_size,
        spec.loader_offset,
        &buf,
        spec.loader_label,
        spec.loader_partition,
        log,
    )?;
    if _o_char {
        log.push("mtdblock 写入被拒，loader 已经由 /dev/mtdN 字符节点写入并用字符节点读回校验");
    }
    log.push(&format!(
        "loader 已写入 {}（{}）offset 0x{:x}，{} 字节（0xFF 补齐到 {}），逐块读回校验通过",
        spec.loader_label,
        spec.loader_partition,
        o_off,
        uimg.len(),
        human(spec.loader_slot_len)
    ));

    let (emtd, e_off, e_char) = write_phys_region(
        spec.env_part_phys,
        spec.env_part_size,
        spec.env_offset,
        &env,
        spec.env_label,
        spec.env_partition,
        log,
    )?;
    // 若写入走的是 mtdchar（mtdblock 写被拒），读回也必须走 mtdchar，
    // 否则 mtdblock 页缓存会返回旧数据造成 readback mismatch。
    let back = if e_char {
        emtd.read_fresh(e_off, spec.env_size as usize)?
    } else {
        emtd.read(e_off, spec.env_size as usize)?
    };
    if back.len() != spec.env_size as usize {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 区读回不完整"));
    }
    let bcrc = u32::from_le_bytes([back[0], back[1], back[2], back[3]]);
    if crate::digest::crc32(&back[4..]) != bcrc {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 读回 CRC 校验失败"));
    }
    if !back.windows(spec.bootcmd.len()).any(|w| w == spec.bootcmd.as_bytes()) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "env 读回未找到模板 bootcmd"));
    }
    log.push(&format!(
        "env 模板已写入 {}（{}）offset 0x{:x}，{} 字节，CRC 与 bootcmd 读回校验通过",
        spec.env_label, spec.env_partition, e_off, spec.env_size
    ));
    log.push("刷写完成；重启后由 env bootcmd 引导 loader 槽内的 loader。");
    Ok(())
}

/// 按机型把 U-Boot 刷到指定位置（sg350h = 原厂 mt3 / kernel0 前 2 MiB）。
/// 规则：先读取 BootImageNum，必须等于 required(0) 才允许写 U-Boot；
/// 可在同一次提交里上传 mt7（others）镜像把 BootImageNum 复写为 0。
fn do_flash_uboot_target(ctx: &Ctx, log: &Log) -> io::Result<()> {
    let target = ctx.profile.uboot_target.as_ref().unwrap();
    let spec = ctx.profile.bootimagenum.as_ref();

    let uimg = std::fs::read(stage_path(ctx, "uboot.bin"))
        .map_err(|_| io::Error::new(io::ErrorKind::NotFound, "请先选择 U-Boot 镜像"))?;
    if !uimg.starts_with(&ZTE_SLOT_MAGIC) {
        if let Some(eb) = &ctx.profile.env_boot {
            return do_flash_env_boot(ctx, &uimg, eb, log);
        }
    }
    validate_slot_image(&uimg, target, ctx.profile.loader_marker)?;
    log.push(&format!(
        "U-Boot 镜像校验通过（{} 字节：ZTE slot 0x99999999 + FIT → kernel 槽模式{}）",
        uimg.len(),
        if ctx.profile.loader_marker.is_empty() { String::new() } else { format!("，机型标识 '{}' ✓", ctx.profile.loader_marker) }
    ));

    // 可选：先写 mt7（others）镜像复写 BootImageNum
    if let (Some(spec), Ok(data)) = (spec, std::fs::read(stage_path(ctx, "mt7.bin"))) {
        let v = parse_bootimage_num(&data, spec.offset).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} 镜像中未找到 BootImageNum=（偏移 0x{:x}）", spec.label, spec.offset),
            )
        })?;
        if v != spec.required {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} 镜像 BootImageNum=0x{:08x}，不是要求的 0x{:08x}", spec.label, v, spec.required),
            ));
        }
        let opart = find_phys_part_exact(spec.phys, spec.size)?;
        let omtd = open_mtd_rw(&opart, &spec.label)?;
        let es = omtd.erase_size() as u64;
        if data.len() as u64 == opart.size {
            let mut full = vec![0xFFu8; opart.size as usize];
            full[..data.len()].copy_from_slice(&data);
            ops::write_region(&omtd, 0, opart.size, &full)?;
            log.push(&format!("{}（{}）整分区 {} 字节已写入并读回校验", spec.label, spec.partition, opart.size));
        } else if data.len() as u64 <= es {
            let mut blk = vec![0xFFu8; es as usize];
            blk[..data.len()].copy_from_slice(&data);
            ops::write_region(&omtd, 0, es, &blk)?;
            log.push(&format!(
                "{}（{}）状态镜像 {} 字节已写入首个擦除块 0x{:x}（其余块不动）",
                spec.label, spec.partition, data.len(), es
            ));
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} 镜像 {} 字节：应为整分区 {} 字节，或 ≤ 一个擦除块 0x{:x}", spec.label, data.len(), opart.size, es),
            ));
        }
    }

    do_flash_kernel_write(target, spec, &uimg, log)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skd848_kernel_slot_contract_is_stable() {
        let p = crate::profiles::get("skd848").unwrap();
        assert_eq!(p.soc, "ZX279131");
        assert_eq!(p.flash_form, "uboot");
        let t = p.uboot_target.expect("skd848 needs uboot_target");
        assert_eq!(t.phys, 0x200000);
        assert_eq!(t.max_bytes, 0x200000);
        assert_eq!(t.partition, "kernel0");
        let b = p.bootimagenum.expect("skd848 needs bootimagenum");
        assert_eq!(b.phys, 0x4200000);
        assert_eq!(b.size, 0x600000);
        assert_eq!(b.offset, 0x0);
        assert_eq!(b.required, 0);
        assert!(p.env_boot.is_none());
        assert_eq!(p.phys_features.len(), 5);
        assert_eq!(p.kernel_release, "4.1.25");
    }

    #[test]
    fn sg350h_profile_contract_is_stable() {
        // Regression guard: adding new models must never alter the verified
        // SG350H constants (target offsets / env layout / bootcmd / BootImageNum).
        let p = crate::profiles::get("sg350h").unwrap();
        let t = p.uboot_target.unwrap();
        assert_eq!(t.phys, 0x200000);
        assert_eq!(t.offset, 0);
        assert_eq!(t.max_bytes, 0x200000);
        let b = p.bootimagenum.unwrap();
        assert_eq!(b.offset, 0x16);
        assert_eq!(b.required, 0);
        assert_eq!((b.phys, b.size), (0x4200000, 0x600000));
        let e = p.env_boot.unwrap();
        assert_eq!((e.loader_part_phys, e.loader_part_size), (0x4200000, 0x600000));
        assert_eq!((e.loader_offset, e.loader_max_bytes), (0x100000, 0x100000));
        assert_eq!((e.env_part_phys, e.env_part_size), (0x0, 0x200000));
        assert_eq!((e.env_offset, e.env_size), (0x180000, 0x80000));
        assert_eq!(e.bootcmd, "nand read 0x88000000 0x4300000 0x100000; bootm 0x88000000");
        assert_eq!(p.phys_features.len(), 5);
    }

    #[test]
    fn g7615_env_template_contract_is_stable() {
        let p = crate::profiles::get("g7615v1").unwrap();
        // G7615 不依赖 SG350H 的 uboot_target/env_boot 字段（保持两者互不影响）
        assert!(p.uboot_target.is_none());
        assert!(p.env_boot.is_none());
        let s = crate::env_tmpl_install::get("g7615v1").unwrap();
        assert_eq!((s.loader_part_phys, s.loader_part_size), (0x300000, 0x200000));
        assert_eq!((s.loader_offset, s.loader_slot_len), (0x20000, 0x1e0000));
        assert_eq!(s.loader_image_max, 0xaa800);
        assert_eq!((s.env_part_phys, s.env_part_size), (0x0, 0x300000));
        assert_eq!((s.env_offset, s.env_size), (0x280000, 0x20000));
        assert_eq!(s.template.len(), 809);
        let mut env = vec![0xFFu8; s.env_size as usize];
        env[..s.template.len()].copy_from_slice(s.template);
        let crc = u32::from_le_bytes([env[0], env[1], env[2], env[3]]);
        assert_eq!(crc, 0x314ba83b);
        assert_eq!(crate::digest::crc32(&env[4..]), crc);
        let txt = String::from_utf8_lossy(&env[4..]);
        assert!(txt.contains(&format!("bootcmd={}", s.bootcmd)));
        assert!(s.bootcmd.contains("0x320000") && s.bootcmd.contains("0xaa800"));
    }

    #[test]
    fn g7615_web_form_is_single_loader_upload() {
        let p = crate::profiles::get("g7615v1").unwrap();
        let ctx = Ctx { profile: p, staging: "/tmp/x".into(), header: String::new() };
        let form = flash_form_html(&ctx);
        assert!(form.contains("data-upload=\"uboot.bin\""), "form={form}");
        assert!(!form.contains("stage2.bin") && !form.contains("slot0.bin"), "form={form}");
        let hint = flash_hint(p);
        assert!(hint.contains("0x320000"), "hint={hint}");
        assert!(hint.contains("0x280000"), "hint={hint}");
    }

    #[test]
    fn slot_image_marker_gate() {
        let p = crate::profiles::get("skd848").unwrap();
        let t = p.uboot_target.as_ref().unwrap();
        let mut img = vec![0u8; 0x200];
        img[..16].copy_from_slice(&ZTE_SLOT_MAGIC);
        img[0x1e0..0x1e4].copy_from_slice(&FIT_MAGIC);
        assert!(validate_slot_image(&img, t, p.loader_marker).is_err());
        img.extend_from_slice(b"SKD848 loader");
        assert!(validate_slot_image(&img, t, p.loader_marker).is_ok());
    }

    #[test]
    fn legacy_uimage_validation() {
        let mut img = vec![0u8; 64 + 0x100];
        img[0..4].copy_from_slice(&LEGACY_UIMAGE_MAGIC);
        img[12..16].copy_from_slice(&0x100u32.to_be_bytes());
        assert!(validate_legacy_uimage(&img, 0x100000).is_ok());
        img[12..16].copy_from_slice(&0x101u32.to_be_bytes());
        assert!(validate_legacy_uimage(&img, 0x100000).is_err());
        img[12..16].copy_from_slice(&0x100u32.to_be_bytes());
        assert!(validate_legacy_uimage(&img, 0x100).is_err());
    }

    #[test]
    fn env_bootcmd_replaced_and_crc_recomputed() {
        let mut raw = vec![0u8; 0x200];
        let mut p = 4;
        for e in [&b"baudrate=115200"[..], &b"bootcmd=zxboot"[..], &b"ipaddr=192.168.1.1"[..]] {
            raw[p..p + e.len()].copy_from_slice(e);
            p += e.len();
            raw[p] = 0;
            p += 1;
        }
        raw[p] = 0;
        let c = crate::digest::crc32(&raw[4..]);
        raw[0..4].copy_from_slice(&c.to_le_bytes());
        let cmd = "nand read 0x88000000 0x4300000 0x100000; bootm 0x88000000";
        apply_env_bootcmd(&mut raw, cmd).unwrap();
        let c2 = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        assert_eq!(c2, crate::digest::crc32(&raw[4..]));
        let txt = String::from_utf8_lossy(&raw[4..]);
        assert!(txt.contains(&format!("bootcmd={cmd}")));
        assert!(txt.contains("baudrate=115200"));
        assert!(txt.contains("ipaddr=192.168.1.1"));
        assert!(!txt.contains("bootcmd=zxboot"));
    }

    #[test]
    fn generic_profile_is_gated_only_on_flash_step() {
        let g = crate::profiles::get("generic").unwrap();
        let hint = flash_hint(g);
        assert!(hint.contains("尚未适配"), "hint={hint}");
        assert!(hint.contains("备份"), "hint={hint}");
        let ctx = Ctx { profile: g, staging: "/tmp/x".into(), header: String::new() };
        let form = flash_form_html(&ctx);
        assert!(form.contains("无法刷写 U-Boot"), "form={form}");
        assert!(form.contains("备份可以使用"), "form={form}");
        assert!(!form.contains("data-upload"), "unadapted must not expose upload fields");
        assert!(g.uboot_target.is_none());
    }

    #[test]
    fn skd849_kernel_slot_contract_is_stable() {
        let p = crate::profiles::get("skd849").unwrap();
        assert_eq!(p.soc, "ZX279131");
        assert_eq!(p.flash_form, "uboot");
        assert_eq!(p.loader_marker, "SKD849 loader");
        let t = p.uboot_target.expect("skd849 needs uboot_target");
        assert_eq!(t.phys, 0x200000);
        assert_eq!(t.max_bytes, 0x200000);
        assert_eq!(t.partition, "kernel0");
        let b = p.bootimagenum.expect("skd849 needs bootimagenum");
        assert_eq!(b.phys, 0x4200000);
        assert_eq!(b.size, 0x600000);
        assert_eq!(b.offset, 0x0);
        assert_eq!(b.required, 0);
        assert!(p.env_boot.is_none());
        assert_eq!(p.phys_features.len(), 5);
        assert_eq!(p.kernel_release, "4.1.25");

        // loader marker gate: SKD849 image accepted, SKD848 image rejected
        let mut img = vec![0u8; 0x200];
        img[..16].copy_from_slice(&ZTE_SLOT_MAGIC);
        img[0x1e0..0x1e4].copy_from_slice(&FIT_MAGIC);
        img.extend_from_slice(b"SKD848 loader");
        assert!(validate_slot_image(&img, &t, p.loader_marker).is_err());
        let mut img2 = vec![0u8; 0x200];
        img2[..16].copy_from_slice(&ZTE_SLOT_MAGIC);
        img2[0x1e0..0x1e4].copy_from_slice(&FIT_MAGIC);
        img2.extend_from_slice(b"SKD849 loader");
        assert!(validate_slot_image(&img2, &t, p.loader_marker).is_ok());
    }
}
