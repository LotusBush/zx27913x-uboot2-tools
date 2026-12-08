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
use crate::profiles::Profile;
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

fn flash_form_html(p: &Profile) -> String {
    let s2 = p.regions.iter().find(|r| r.name == "stage2");
    match p.flash_form {
        "standard" => format!(
            "<div class=\"row\"><div><label>第三方 U-Boot 固件（标准 {} 整 boot 镜像，或 stage2 区 {} 镜像）</label><input type=\"file\" id=\"uboot.bin\"></div></div>",
            human(p.regions.iter().map(|r| r.start + r.len).max().unwrap_or(0)),
            s2.map(|r| human(r.len)).unwrap_or_default()),
        "zte3m" => format!(
            "<div class=\"row\"><div><label>stage2 镜像（0x{:x}，{}，可写）</label><input type=\"file\" id=\"stage2.bin\"></div><div><label>槽 A 镜像（可选，{}）</label><input type=\"file\" id=\"slot0.bin\"></div></div><div class=\"row\"><div><label>槽 B 镜像（可选，{}）</label><input type=\"file\" id=\"slot1.bin\"></div></div>",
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
            let flash_form = flash_form_html(ctx.profile);
            let page = PAGE
                .replace("{{VERSION}}", env!("CARGO_PKG_VERSION"))
                .replace("{{PROFILE}}", ctx.profile.id)
                .replace("{{TITLE}}", ctx.profile.title)
                .replace("{{SOC}}", ctx.profile.soc)
                .replace("{{BOOT}}", ctx.profile.boot_partition)
                .replace("{{KERNEL}}", ctx.profile.kernel_release)
                .replace("{{HEADER}}", &ctx.header)
                .replace("{{PARTITIONS}}", &rows)
                .replace("{{REGIONS}}", &regions)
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
    ops::check_kernel(ctx.profile, true)?;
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
