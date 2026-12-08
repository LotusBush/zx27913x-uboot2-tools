//! Dependency-free HTTP/1.1 server for the browser workflow.
//!
//! Compatibility rule (user directive): one binary must span every ZX279131/132/133
//! device (and the same idea covers AN7581/AN7583 boards from Bell, Fenghuo,
//! Jiulian, H3C, ZNXT...), so this uses ONLY libc + generic kernel APIs:
//! /proc/mtd, /sys/class/mtd, /dev/mtd*, MEMGETINFO/MEMERASE/MEMISBAD. No
//! runtime dependencies, no vendor ioctls. Lowest kernel seen in this family:
//! 4.1.25+ (SK-D848), so nothing newer than 4.1 is required.
use crate::env as envmod;
use crate::manifest;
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
    println!("serving profile {} on http://{}/  (staging dir {})", profile.id, listen, staging);
    println!("flow: download every partition you want to keep -> upload manifest + boot backup -> flash.");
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
                    let protected = ctx.profile.protected_partitions.contains(&part.name.as_str());
                    rows.push_str(&format!(
                        "<tr><td>mtd{}</td><td>{}</td><td>0x{:x}</td><td><a href=\"/backup/mtd/{}\">{}</a></td></tr>",
                        part.index, part.name.replace('<', "&lt;"), part.size, part.index,
                        if protected { "下载（只读）" } else { "下载" }
                    ));
                }
            }
            let mut regions = String::new();
            for r in ctx.profile.regions {
                regions.push_str(&format!(
                    "<tr><td>{}</td><td>0x{:x}+0x{:x}</td><td>{}</td><td><a href=\"/backup/region/{}\">下载</a></td></tr>",
                    r.name, r.start, r.len, if r.write { "可写" } else { "只读" }, r.name
                ));
            }
            let page = PAGE
                .replace("{{VERSION}}", env!("CARGO_PKG_VERSION"))
                .replace("{{PROFILE}}", ctx.profile.id)
                .replace("{{TITLE}}", ctx.profile.title)
                .replace("{{SOC}}", ctx.profile.soc)
                .replace("{{BOOT}}", ctx.profile.boot_partition)
                .replace("{{KERNEL}}", ctx.profile.kernel_release)
                .replace("{{HEADER}}", &ctx.header)
                .replace("{{PARTITIONS}}", &rows)
                .replace("{{REGIONS}}", &regions);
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
        ("POST", "/api/verify") => {
            let log = Log::new();
            let r = verify_staged(ctx, &log);
            reply(&mut stream, &format!("{}{}", log.take(), { let x = r.map(|_| "清单校验通过".to_string()).unwrap_or_else(|e| format!("拒绝: {e}")); x }))?;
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

/// The device cannot see the operator's backup set, so the browser flow demands
/// the manifest plus the file it lists. No verified manifest => no write.
fn verify_staged(ctx: &Ctx, log: &Log) -> io::Result<()> {
    let text = std::fs::read_to_string(stage_path(ctx, "manifest")).map_err(|_| io::Error::new(io::ErrorKind::NotFound, "第一步：上传备份清单（backup 生成的 <profile>.sha256）"))?;
    let boot = std::fs::read(stage_path(ctx, "boot_backup")).map_err(|_| io::Error::new(io::ErrorKind::NotFound, format!("第一步：上传本页面下载的 {}（引导分区）备份", ctx.profile.boot_partition)))?;
    manifest::verify(&text, &[(ctx.profile.boot_partition.to_string(), boot)], ctx.profile, log)
}

fn do_flash(ctx: &Ctx, query: &str, log: &Log) -> io::Result<()> {
    verify_staged(ctx, log)?;
    ops::check_kernel(ctx.profile, true)?;
    let (mtd, _) = ops::preflight(ctx.profile, false, true)?;
    let target = q(query, "target");
    let image = std::fs::read(stage_path(ctx, &format!("{target}.bin"))).map_err(|_| io::Error::new(io::ErrorKind::NotFound, format!("没有上传 {target} 镜像（第二步先上传）")))?;
    match target.as_str() {
        "stage2" => {
            let region = ctx.profile.regions.iter().find(|r| r.name == "stage2").ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "profile 无 stage2 区"))?;
            if !region.write {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "profile 禁止写 stage2"));
            }
            if image.len() as u64 > region.len {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("镜像 {} 字节 > 区域 {}", image.len(), region.len)));
            }
            log.push(&format!("写 stage2 @0x{:x} ({} 字节)", region.start, image.len()));
            ops::write_region(&mtd, region.start, region.len, &image)?;
            log.push("stage2 已写入并读回校验");
        }
        "slot0" | "slot1" => {
            let idx = if target == "slot0" { 0usize } else { 1usize };
            let (start, len) = *ctx.profile.slots.get(idx).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "profile 无该槽位"))?;
            let cap = std::cmp::min(len, ctx.profile.slot_max_bytes);
            if !ops::region_is_blank(&mtd, start, cap)? {
                let sha = mtd.hash_region(start, cap)?;
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("槽位 {idx} @0x{start:x} 非空白 (sha {})；厂商板级数据可能在此。要放行请用命令行加 --allow-nonblank-slot", &sha[0..16])));
            }
            if image.len() as u64 > cap {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("镜像 {} 字节 > 槽容量 {}", image.len(), cap)));
            }
            log.push(&format!("写 slot {idx} @0x{start:x} ({} 字节)", image.len()));
            ops::write_region(&mtd, start, len, &image)?;
            log.push(&format!("slot {idx} 已写入并读回校验"));
        }
        other => return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("未知目标 {other}"))),
    }
    Ok(())
}

fn do_env(ctx: &Ctx, query: &str, log: &Log) -> io::Result<()> {
    verify_staged(ctx, log)?;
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
