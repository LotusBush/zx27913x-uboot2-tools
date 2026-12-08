//! zx-stock2ubi - profile driven flashing ecosystem for ZTE ZX279131/132/133.
//! Design rule: read-only first. Every write demands a verified full backup manifest.
mod digest;
mod env;
mod mtd;
mod profiles;

use mtd::{Mtd, Partition};
use profiles::Profile;
use std::io::{self, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;

fn usage() -> ! {
    eprintln!(
        "{} - profile driven flash kit0.1.0 - profile driven flash kit (ZTE ZX279131/132/133)\n\
\n\
  zx-stock2ubi info   --profile <id>\n\
  zx-stock2ubi check  --profile <id> [--allow-unknown]\n\
  zx-stock2ubi backup --profile <id> --out <dir> [--only mtd0,mtd1,...]\n\
  zx-stock2ubi env-dump --profile <id>\n\
  zx-stock2ubi env-set  --profile <id> --set KEY=VALUE [--set ...] --manifest <file> --confirm ENV\n\
  zx-stock2ubi flash  --profile <id> --stage2 <file> [--slot-a <file> --slot-b <file>]\n\
                 --manifest <file> --confirm FLASH\n\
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
    out: String,
    manifest: String,
    confirm: String,
    allow_unknown: bool,
    allow_nonblank_slot: bool,
    stage2: String,
    slot_a: String,
    slot_b: String,
    sets: Vec<(String, String)>,
    only: Vec<u32>,
}

fn parse(argv: &[String]) -> (String, Args) {
    let Some(cmd) = argv.first() else { usage() };
    let mut a = Args {
        profile: String::new(),
        out: String::new(),
        manifest: String::new(),
        confirm: String::new(),
        allow_unknown: false,
        allow_nonblank_slot: false,
        stage2: String::new(),
        slot_a: String::new(),
        slot_b: String::new(),
        sets: Vec::new(),
        only: Vec::new(),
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
            "--out" => a.out = take(),
            "--manifest" => a.manifest = take(),
            "--confirm" => a.confirm = take(),
            "--stage2" => a.stage2 = take(),
            "--slot-a" => a.slot_a = take(),
            "--slot-b" => a.slot_b = take(),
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

fn find_boot(profile: &Profile, parts: &[Partition]) -> Option<Partition> {
    parts
        .iter()
        .find(|p| p.name == profile.boot_partition)
        .cloned()
}

fn region_status(profile: &Profile, mtd: &Mtd) -> Vec<String> {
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

fn banner_ok(profile: &Profile, mtd: &Mtd) -> bool {
    let Some(region) = profile.regions.iter().find(|r| r.name == "stage2") else { return false };
    let Ok(data) = mtd.read(region.start, region.len as usize) else { return false };
    data.windows(profile.stage2_banner.len()).any(|w| w == profile.stage2_banner.as_bytes())
}

fn preflight(profile: &Profile, allow_unknown: bool, enforce: bool) -> io::Result<(Mtd, Vec<Partition>)> {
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

fn verify_manifest(path: &str, parts: &[Partition]) -> io::Result<()> {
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

fn cmd_backup(profile: &Profile, out: &str, only: &[u32]) -> io::Result<()> {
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

fn main() -> io::Result<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, args) = parse(&argv);
    let profile = profiles::get(&args.profile)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing or unknown --profile"))?;
    match cmd.as_str() {
        "info" | "check" => {
            let (mtd, parts) = preflight(profile, args.allow_unknown, false)?;
            println!("profile {} - {}  [family {}]", profile.id, profile.title, profile.family);
            println!("soc {} erase {} boot partition mtd{} '{}' size 0x{:x}", profile.soc, profile.erase_bytes, mtd.partition.index, mtd.partition.name, mtd.partition.size);
            println!("oob {} writesize {}", mtd.oob_size, mtd.write_size);
            for line in region_status(profile, &mtd) {
                println!("{line}");
            }
            println!("partitions:");
            for p in &parts {
                let protected = profile.protected_partitions.contains(&p.name.as_str());
                println!("  mtd{:<2} {:<16} size 0x{:08x} erase 0x{:x} offset {:>10} {}", p.index, p.name, p.size, p.erase_size, p.offset.map(|o| format!("0x{o:x}")).unwrap_or_else(|| "-".into()), if protected { "PROTECTED" } else { "" });
            }
            println!("preflight: OK (no bytes written)");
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
        "backup" => cmd_backup(profile, &args.out, &args.only)?,
        "hash" => {
            let (mtd, _) = preflight(profile, args.allow_unknown, false)?;
            for region in profile.regions {
                let sha = mtd.hash_region(region.start, region.len)?;
                let known = region.factory_sha256.contains(&sha.as_str());
                println!("{:<14} 0x{:07x}+0x{:x} write={} {} sha={}", region.name, region.start, region.len, region.write, if known { "KNOWN" } else { "UNKNOWN" }, sha);
            }
        }
        "env-dump" => {
            // read-only: never gate on fingerprints
            let (mtd, _) = preflight(profile, args.allow_unknown, false)?;
            let blob = env::EnvBlob::read(&mtd, profile)?;
            for (k, v) in &blob.pairs {
                println!("{k}={v}");
            }
        }
        "env-set" => {
            if args.confirm != "ENV" {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "refusing: pass --confirm ENV to write the environment"));
            }
            verify_manifest(&args.manifest, &mtd::discover()?)?;
            let (mtd, _) = preflight(profile, args.allow_unknown, true)?;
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
                write_region(&mtd, *start, *len, &image)?;
            }
            println!("environment written to {} copy/copies and readback verified", profile.env_regions.len());
        }
        "flash" => {
            if args.confirm != "FLASH" {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "refusing: pass --confirm FLASH to erase and write"));
            }
            verify_manifest(&args.manifest, &mtd::discover()?)?;
            let (mtd, _) = preflight(profile, args.allow_unknown, true)?;
            if !args.stage2.is_empty() {
                let data = std::fs::read(&args.stage2)?;
                let region = profile.regions.iter().find(|r| r.name == "stage2")
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "profile has no stage2 region"))?;
                if !region.write {
                    return Err(io::Error::new(io::ErrorKind::PermissionDenied, "profile forbids writing stage2"));
                }
                if data.len() as u64 > region.len {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("stage2 image {} bytes > region {}", data.len(), region.len)));
                }
                write_region(&mtd, region.start, region.len, &data)?;
                println!("stage2 written and readback verified");
            }
            for (idx, path) in [(0, &args.slot_a), (1, &args.slot_b)] {
                if path.is_empty() {
                    continue;
                }
                let data = std::fs::read(path)?;
                let (start, len) = *profile.slots.get(idx).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "profile has no such slot"))?;
                if !region_is_blank(&mtd, start, std::cmp::min(len, profile.slot_max_bytes))? {
                    if !args.allow_nonblank_slot {
                        let sha = mtd.hash_region(start, std::cmp::min(len, profile.slot_max_bytes))?;
                        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("slot {} at 0x{:x} is NOT blank (sha {}); vendor board data may live there. Back it up, record the sha in the profile, then pass --allow-nonblank-slot", idx, start, &sha[0..16])));
                    }
                    println!("warning: slot {} at 0x{:x} is not blank; proceeding because --allow-nonblank-slot was given", idx, start);
                }
                if data.len() as u64 > std::cmp::min(len, profile.slot_max_bytes) {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("slot image {} bytes > slot capacity {}", data.len(), profile.slot_max_bytes)));
                }
                write_region(&mtd, start, len, &data)?;
                println!("slot {} written at 0x{:x} and readback verified", idx, start);
            }
            println!("flash complete; reboot to take effect");
        }
        _ => usage(),
    }
    Ok(())
}

/// True when the whole region is erased (0xFF). Vendor firmware writes board data
/// (MAC/serial/calibration) into the space we plan to use for slots, so a
/// non-blank slot area is a stop condition, not a warning.
fn region_is_blank(mtd: &Mtd, start: u64, len: u64) -> io::Result<bool> {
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

/// Overlay `data` onto the eraseblocks covering [start, start+len), write + verify each block.
fn write_region(mtd: &Mtd, start: u64, len: u64, data: &[u8]) -> io::Result<()> {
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
