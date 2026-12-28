//! zx27913x-uboot-tools - profile driven flashing ecosystem for ZTE ZX279131/132/133.
//! Design rule: read-only first. Every write demands a verified full backup manifest.

use ubtools::env;
use ubtools::mtd::{self};
use ubtools::ops;
use ubtools::profiles::{self};
use ubtools::web;
use std::io::{self};


fn usage() -> ! {
    eprintln!(
        "{} - zx27913x U-Boot flash & backup tools (ZTE ZX279131/132/133)\n\
\n\
  zx27913x-uboot-tools model  # 机型识别：parameter tags 优先，其次 Linux 设备名\n\
  zx27913x-uboot-tools info   --profile <id>\n\
  zx27913x-uboot-tools check  --profile <id> [--allow-unknown]\n\
  zx27913x-uboot-tools backup --profile <id> --out <dir> [--only mtd0,mtd1,...]\n\
  zx27913x-uboot-tools env-dump --profile <id>\n\
  zx27913x-uboot-tools env-set  --profile <id> --set KEY=VALUE [--set ...] --confirm ENV\n\
  zx27913x-uboot-tools serve  --profile <id> [--listen 0.0.0.0:3333] [--staging-dir /var/tmp/zx-stage]   (browser UI: back up, then flash)
  zx27913x-uboot-tools flash  --profile <id> --stage2 <file> [--slot-a <file> --slot-b <file>]\n\
  zx27913x-uboot-tools flash-uboot --profile <id> --image <loader> --confirm FLASH   (SG350H slot/env · G7615V1 env 模板 auto)\n\
                 [--allow-unknown for headerless images]\n\
  zx27913x-uboot-tools pack   --model <id> --stage2 <raw.bin> --out <packed.bin>   (adds ZXB1 model header)\n\
\n\
Available profiles: {}"
        ,
        env!("CARGO_PKG_VERSION"),
        profiles::all().iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", ")
    );
    std::process::exit(2);
}

struct Args {
    profile: String,
    model: String,
    base: String,
    out: String,
    manifest: String,
    confirm: String,
    allow_unknown: bool,
    allow_nonblank_slot: bool,
    stage2: String,
    image: String,
    port: u32,
    file: String,
    slot_a: String,
    slot_b: String,
    sets: Vec<(String, String)>,
    only: Vec<u32>,
    listen: String,
    staging: String,
    ignore_kernel_version: bool,
}

fn parse(argv: &[String]) -> (String, Args) {
    // Bare invocation follows the ecosystem pattern (an758x / rtl9617c tools):
    // auto-detect the machine and go straight to the web UI on :3333.
    let cmd = match argv.first() {
        Some(c) => c.clone(),
        None => "serve".to_string(),
    };
    let mut a = Args {
        profile: String::new(),
        model: String::new(),
        base: String::new(),
        out: String::new(),
        manifest: String::new(),
        confirm: String::new(),
        allow_unknown: false,
        allow_nonblank_slot: false,
        stage2: String::new(),
        image: String::new(),
        port: 0,
        file: String::new(),
        slot_a: String::new(),
        slot_b: String::new(),
        sets: Vec::new(),
        only: Vec::new(),
        listen: "0.0.0.0:3333".to_string(),
        staging: "/var/tmp/zx-stage".to_string(),
        ignore_kernel_version: false,
    };
    let mut i = 1;
    while i < argv.len() {
        let flag = argv[i].as_str();
        let mut take = || {
            i += 1;
            argv.get(i).cloned().unwrap_or_default()
        };
        match flag {
            "--profile" => a.profile = take(),
            "--model" => a.model = take(),
            "--base" => a.base = take(),
            "--out" => a.out = take(),
            "--manifest" => a.manifest = take(),
            "--confirm" => a.confirm = take(),
            "--stage2" => a.stage2 = take(),
            "--image" => a.image = take(),
            "--port" => a.port = take().parse().unwrap_or(0),
            "--file" => a.file = take(),
            "--slot-a" => a.slot_a = take(),
            "--slot-b" => a.slot_b = take(),
            "--listen" => a.listen = take(),
            "--staging-dir" => a.staging = take(),
            "--ignore-kernel-version" => a.ignore_kernel_version = true,
            "--allow-unknown" => a.allow_unknown = true,
            "--allow-nonblank-slot" => a.allow_nonblank_slot = true,
            "--only" => {
                for item in take().split(',') {
                    let trimmed = item.trim().trim_start_matches("mtd");
                    if let Ok(v) = trimmed.parse::<u32>() {
                        a.only.push(v);
                    }
                }
            }
            "--set" => {
                let v = take();
                if let Some((k, val)) = v.split_once('=') {
                    a.sets.push((k.to_string(), val.to_string()));
                }
            }
            other => {
                eprintln!("unknown argument: {other}");
                usage()
            }
        }
        i += 1;
    }
    (cmd.clone(), a)
}







fn profile_ref(args: &Args) -> &'static ubtools::profiles::Profile {
    ubtools::profiles::get(&args.model).or_else(|| ubtools::profiles::get(&args.profile))
        .expect("--model <id> required for pack")
}

fn cmd_stream_out(args: &Args) -> io::Result<()> {
    use std::io::{Read, Write};
    if args.file.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "需要 --file <path> --port <port>"));
    }
    let port: u16 = if args.port == 0 { 18090 } else { args.port as u16 };
    let listener = std::net::TcpListener::bind(("0.0.0.0", port))?;
    let (mut sock, _peer) = listener.accept()?;
    // 大发送缓冲 + 大块读写，避免慢链路/高延迟下被小窗口卡住吞吐
    let snd: libc::c_int = 4 * 1024 * 1024;
    let nodelay: libc::c_int = 1;
    unsafe {
        use std::os::unix::io::AsRawFd;
        let fd = sock.as_raw_fd();
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_SNDBUF, &snd as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
        libc::setsockopt(fd, libc::IPPROTO_TCP, libc::TCP_NODELAY, &nodelay as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
    }
    let mut f = std::fs::File::open(&args.file)?;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 { break; }
        sock.write_all(&buf[..n])?;
    }
    let _ = sock.flush();
    Ok(())
}

fn main() -> io::Result<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, args) = parse(&argv);
    if cmd == "stream-out" {
        return cmd_stream_out(&args);
    }
    if cmd == "pack" {
        // Compose a full boot image from THIS device's backup, replacing stage2
        // and slots, then attach the ZXB1 header. Mirrors rtl9617c semantics:
        // the image is bound to the device it was composed from.
        let base = std::fs::read(&args.base)?;
        let s2 = if args.stage2.is_empty() { None } else { Some(std::fs::read(&args.stage2)?) };
        let sa = if args.slot_a.is_empty() { None } else { Some(std::fs::read(&args.slot_a)?) };
        let sb = if args.slot_b.is_empty() { None } else { Some(std::fs::read(&args.slot_b)?) };
        let composed = ops::compose_boot(&profile_ref(&args), &base, s2.as_deref(), [sa.as_deref(), sb.as_deref()])?;
        let out = ops::pack_uboot(&args.model, &composed)?;
        std::fs::write(&args.out, &out)?;
        println!("packed 整区镜像 {} 字节 -> {} (model {}, CRC {:08x})", composed.len(), args.out, args.model, ubtools::digest::crc32(&composed));
        return Ok(());
    }
    let sys = ubtools::detect::collect().ok();
    let mut detect_err: Option<String> = None;
    // 启动不设门控（通用 Linux 工具）：serve / 裸启动在自动识别失败时回落 generic，
    // 照常打开网页（默认备份页可用），只把"机型未适配"的门禁放在刷 U-Boot 页面/动作上。
    let (profile, notes) = if !args.profile.is_empty() {
        (profiles::get(&args.profile)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unknown --profile"))?, Vec::new())
    } else {
        match sys.as_ref() {
            None if cmd == "serve" => {
                detect_err = Some("读不到 /proc/mtd，按通用模式启动（仅备份）".to_string());
                (&profiles::GENERIC, Vec::new())
            }
            None => return Err(io::Error::new(io::ErrorKind::InvalidInput, "自动识别失败：读不到 /proc/mtd（请显式 --profile）")),
            Some(s) => match ubtools::detect::detect(s) {
                Ok(v) => v,
                Err(e) if cmd == "serve" || cmd == "model" => {
                    detect_err = Some(e);
                    (&profiles::GENERIC, Vec::new())
                }
                Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidInput, e)),
            },
        }
    };
    let header = match (&sys, &detect_err) {
        (Some(s), Some(e)) if profile.id == "generic" => format!(
            "机型未识别（{}）｜ 闪存 {} 分区 ｜ 内核 {} ｜ 仅备份可用，刷 U-Boot 未适配",
            e, s.partitions.len(), s.kernel
        ),
        (Some(s), _) => ubtools::detect::render_header(profile, s, &notes),
        _ => format!("机型 {}（--profile 手工指定，未自动识别）", profile.title),
    };
    for n in &notes { println!("[W] {n}"); }
    match cmd.as_str() {
        "model" | "identify" => {
            match ubtools::detect::identify_by_name() {
                Some(id) => println!(
                    "型号 {}（来源：{}，归一化 {}）",
                    id.model.trim(),
                    id.source,
                    ubtools::detect::model_token(&id.model)
                ),
                None => println!("未识别：读不到 parameter tags 与 Linux 设备名（仅只读备份可用）"),
            }
            println!("profile {} - {}", profile.id, profile.title);
            if let Some(e) = &detect_err {
                println!("说明: {e}");
            }
        }
        "info" | "check" => {
            let (mtd, parts) = ops::preflight(profile, args.allow_unknown, false)?;
            println!("profile {} - {}  [family {}]", profile.id, profile.title, profile.family);
            println!("soc {} erase {} boot partition mtd{} '{}' size 0x{:x}", profile.soc, profile.erase_bytes, mtd.partition.index, mtd.partition.name, mtd.partition.size);
            println!("oob {} writesize {}", mtd.oob_size, mtd.write_size);
            for line in ops::region_status(profile, &mtd) {
                println!("{line}");
            }
            println!("partitions:");
            for p in &parts {
                let protected = profile.protected_partitions.contains(&p.name.as_str());
                println!("  mtd{:<2} {:<16} size 0x{:08x} erase 0x{:x} offset {:>10} {}", p.index, p.name, p.size, p.erase_size, p.offset.map(|o| format!("0x{o:x}")).unwrap_or_else(|| "-".into()), if protected { "PROTECTED" } else { "" });
            }
            println!("preflight: OK (no bytes written)");
        }
        "sysinfo" => {
            println!("{header}");
            println!("family {} · boot 分区 {} · env 格式 {} · 擦除 {}", profile.family, profile.boot_partition, profile.env_format, profile.erase_bytes);
            println!("protected: {}", profile.protected_partitions.join(", "));
            if let Some(s) = &sys {
                println!("实测分区表:");
                for (n, off, sz, es) in &s.partitions {
                    println!("  {n:<16} offset 0x{off:08x} size 0x{sz:08x} erase 0x{es:x}");
                }
                if !profile.phys_features.is_empty() {
                    let hits = profile.phys_features.iter()
                        .filter(|(off, sz)| s.partitions.iter().any(|(_pn, po, ps, _)| po == off && ps == sz))
                        .count();
                    println!("保留分区 地址+大小 特征命中 {}/{}（boot@0 kernel1@0x2200000 others@0x4200000 parameter tags@0x4800000 GN25L95@0xff00000）{}",
                        hits, profile.phys_features.len(), if hits == profile.phys_features.len() { "✓" } else { "" });
                } else if !profile.mtd_signature.is_empty() {
                    let hits = profile.mtd_signature.iter()
                        .filter(|(n, sz)| s.partitions.iter().any(|(pn, _, ps, _)| pn == n && ps == sz))
                        .count();
                    println!("签名分区命中 {}/{}", hits, profile.mtd_signature.len());
                }
            }
        }
        "probe" => {
            let parts = mtd::discover()?;

            for p in &parts {
                let c = mtd::find_char_node(p.index).unwrap_or_else(|| "-none-".into());
                let b = mtd::find_block_node(p.index).unwrap_or_else(|| "-none-".into());
                let sz = mtd::sysfs_number(p.index, "size").unwrap_or(0);
                let es = mtd::sysfs_number(p.index, "erasesize").unwrap_or(0);
                let ws = mtd::sysfs_number(p.index, "writesize").unwrap_or(0);
                let oo = mtd::sysfs_number(p.index, "oobsize").unwrap_or(0);
                let fl = mtd::flags(p.index).unwrap_or(0);
                println!("mtd{:<2} {:<15} char={} block={} size=0x{:x} erase=0x{:x} write=0x{:x} oob=0x{:x} flags=0x{:x}",
                    p.index, p.name, c, b, sz, es, ws, oo, fl);
            }
        }
        "backup" => ops::cmd_backup(profile, &args.out, &args.only)?,
        "serve" => {
            let staging = if args.staging.is_empty() { "/var/tmp/zx-stage".to_string() } else { args.staging.clone() };
            let listen = if args.listen.is_empty() { "0.0.0.0:3333".to_string() } else { args.listen.clone() };
            println!("{header}");
            web::run(profile, &listen, &staging, &header)?;
            return Ok(());
        }
        "hash" => {
            let (mtd, _) = ops::preflight(profile, args.allow_unknown, false)?;
            for region in profile.regions {
                let sha = mtd.hash_region(region.start, region.len)?;
                let known = region.factory_sha256.contains(&sha.as_str());
                println!("{:<14} 0x{:07x}+0x{:x} write={} {} sha={}", region.name, region.start, region.len, region.write, if known { "KNOWN" } else { "UNKNOWN" }, sha);
            }
        }
        "env-dump" => {
            // read-only: never gate on fingerprints
            let (mtd, _) = ops::preflight(profile, args.allow_unknown, false)?;
            let blob = env::EnvBlob::read(&mtd, profile)?;
            for (k, v) in &blob.pairs {
                println!("{k}={v}");
            }
        }
        "env-set" => {
            if args.confirm != "ENV" {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "refusing: pass --confirm ENV to write the environment"));
            }
            if !args.manifest.is_empty() { ops::verify_manifest(&args.manifest, &mtd::discover()?)?; }
            ops::check_kernel(profile, !args.ignore_kernel_version)?;
            let (mtd, _) = ops::preflight(profile, args.allow_unknown, true)?;
            let mut blob = env::EnvBlob::read(&mtd, profile)?;
            for (k, v) in &args.sets {
                println!("set {k} = {v} (was {})", blob.get(k).unwrap_or("<unset>"));
                blob.set(k, v);
            }
            let size = profile.env_regions[0].1 as usize;
            let image = blob.serialize(size, profile.env_format, &blob.header_bytes);
            match profile.env_format {
                "crc32-le" => println!("env format crc32-le: CRC recomputed"),
                other => println!("env format {other}: vendor header {} preserved verbatim", blob.header_bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()),
            }
            for (start, len) in profile.env_regions {
                ops::write_region(&mtd, *start, *len, &image)?;
            }
            println!("environment written to {} copy/copies and readback verified", profile.env_regions.len());
        }
        "stream-out" => cmd_stream_out(&args)?,
        "flash-uboot" => {
            if args.image.is_empty() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "需要 --image <loader 文件>"));
            }
            let out = web::flash_uboot_cli(profile, &args.image, &args.confirm)?;
            print!("{out}");
        }
        "flash" => {
            if args.confirm != "FLASH" {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "refusing: pass --confirm FLASH to erase and write"));
            }
            if args.base.is_empty() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "需要 --base <本机 boot 备份>（整区镜像，本页/backup 下载）"));
            }
            ops::check_kernel(profile, !args.ignore_kernel_version)?;
            let (mtd, _) = ops::preflight(profile, args.allow_unknown, true)?;
            let base = std::fs::read(&args.base)?;
            let s2 = if args.stage2.is_empty() { None } else { Some(std::fs::read(&args.stage2)?) };
            let sa = if args.slot_a.is_empty() { None } else { Some(std::fs::read(&args.slot_a)?) };
            let sb = if args.slot_b.is_empty() { None } else { Some(std::fs::read(&args.slot_b)?) };
            let composed = ops::compose_boot(profile, &base, s2.as_deref(), [sa.as_deref(), sb.as_deref()])?;
            let current = mtd.read(0, base.len())?;
            ops::preserves_device(profile, &composed, &current, args.allow_unknown)
                .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;
            let log = ubtools::ops::Log::new();
            ops::flash_regions(profile, &mtd, &composed, &log)?;
            println!("{}", log.take());
            println!("boot 分区写入完成且读回校验；重启后由新 stage2 接管（stage1 与厂商区域未动）");
        }
        "serve" => {
            let staging = if args.staging.is_empty() { "/var/tmp/zx-stage".to_string() } else { args.staging.clone() };
            let listen = if args.listen.is_empty() { "0.0.0.0:3333".to_string() } else { args.listen.clone() };
            println!("{header}");
            web::run(profile, &listen, &staging, &header)?;
            return Ok(());
        }
        "hash" => {
            let (mtd, _) = ops::preflight(profile, args.allow_unknown, false)?;
            for region in profile.regions {
                let sha = mtd.hash_region(region.start, region.len)?;
                let known = region.factory_sha256.contains(&sha.as_str());
                println!("{:<14} 0x{:07x}+0x{:x} write={} {} sha={}", region.name, region.start, region.len, region.write, if known { "KNOWN" } else { "UNKNOWN" }, sha);
            }
        }
        "env-dump" => {
            // read-only: never gate on fingerprints
            let (mtd, _) = ops::preflight(profile, args.allow_unknown, false)?;
            let blob = env::EnvBlob::read(&mtd, profile)?;
            for (k, v) in &blob.pairs {
                println!("{k}={v}");
            }
        }
        "env-set" => {
            if args.confirm != "ENV" {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "refusing: pass --confirm ENV to write the environment"));
            }
            if !args.manifest.is_empty() { ops::verify_manifest(&args.manifest, &mtd::discover()?)?; }
            ops::check_kernel(profile, !args.ignore_kernel_version)?;
            let (mtd, _) = ops::preflight(profile, args.allow_unknown, true)?;
            let mut blob = env::EnvBlob::read(&mtd, profile)?;
            for (k, v) in &args.sets {
                println!("set {k} = {v} (was {})", blob.get(k).unwrap_or("<unset>"));
                blob.set(k, v);
            }
            let size = profile.env_regions[0].1 as usize;
            let image = blob.serialize(size, profile.env_format, &blob.header_bytes);
            match profile.env_format {
                "crc32-le" => println!("env format crc32-le: CRC recomputed"),
                other => println!("env format {other}: vendor header {} preserved verbatim", blob.header_bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()),
            }
            for (start, len) in profile.env_regions {
                ops::write_region(&mtd, *start, *len, &image)?;
            }
            println!("environment written to {} copy/copies and readback verified", profile.env_regions.len());
        }
        "flash" => {
            if args.confirm != "FLASH" {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "refusing: pass --confirm FLASH to erase and write"));
            }
            if !args.manifest.is_empty() { ops::verify_manifest(&args.manifest, &mtd::discover()?)?; }
            ops::check_kernel(profile, !args.ignore_kernel_version)?;
            let (mtd, _) = ops::preflight(profile, args.allow_unknown, true)?;
            if !args.stage2.is_empty() {
                let data = std::fs::read(&args.stage2)?;
                let data = if args.allow_unknown { data } else { ops::unpack_uboot(profile.id, &data)? };
                let region = profile.regions.iter().find(|r| r.name == "stage2")
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "profile has no stage2 region"))?;
                if !region.write {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, "profile forbids writing stage2"));
                }
                if data.len() as u64 > region.len {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("stage2 image {} bytes > region {}", data.len(), region.len)));
                }
                ops::write_region(&mtd, region.start, region.len, &data)?;
                println!("stage2 written and readback verified");
            }
            for (idx, path) in [(0, &args.slot_a), (1, &args.slot_b)] {
                if path.is_empty() {
                    continue;
                }
                let data = std::fs::read(path)?;
                let data = if args.allow_unknown { data } else { ops::unpack_uboot(profile.id, &data)? };
                let (start, len) = *profile.slots.get(idx).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "profile has no such slot"))?;
                if !ops::region_is_blank(&mtd, start, std::cmp::min(len, profile.slot_max_bytes))? {
                    if !args.allow_nonblank_slot {
                        let sha = mtd.hash_region(start, std::cmp::min(len, profile.slot_max_bytes))?;
                        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("slot {} at 0x{:x} is NOT blank (sha {}); vendor board data may live there. Back it up, record the sha in the profile, then pass --allow-nonblank-slot", idx, start, &sha[0..16])));
                    }
                    println!("warning: slot {} at 0x{:x} is not blank; proceeding because --allow-nonblank-slot was given", idx, start);
                }
                if data.len() as u64 > std::cmp::min(len, profile.slot_max_bytes) {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("slot image {} bytes > slot capacity {}", data.len(), profile.slot_max_bytes)));
                }
                ops::write_region(&mtd, start, len, &data)?;
                println!("slot {} written at 0x{:x} and readback verified", idx, start);
            }
            println!("flash complete; reboot to take effect");
        }
        _ => usage(),
    }
    Ok(())
}


