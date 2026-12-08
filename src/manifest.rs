//! Manifest gate shared by the CLI and the browser UI.
//!
//! The device cannot see the operator's backup set, so a write demands the
//! manifest that `backup` produced *and* at least one file it lists, verified
//! by sha256: (a) >= 2 entries, (b) the boot partition is listed, (c) every
//! uploaded file hashes to its own manifest entry.
use crate::digest;
use crate::ops::Log;
use crate::profiles::Profile;
use std::io::{self};

pub fn verify(manifest: &str, uploads: &[(String, Vec<u8>)], profile: &Profile, log: &Log) -> io::Result<()> {
    let entries = manifest.lines().filter(|l| l.trim().split_whitespace().count() == 2).count();
    if entries < 2 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("清单只有 {entries} 条；真正的备份会列出全部分区。先跑 backup")));
    }
    if !manifest.lines().any(|l| l.contains("boot")) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("清单里没有引导分区（'{}'），而刷入写的正是它", profile.boot_partition)));
    }
    if uploads.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "只上传了清单、没上传备份文件；请把本页面下载的引导分区备份一起上传"));
    }
    for (name, data) in uploads {
        let sha = digest::sha256_hex(data);
        let line = manifest.lines().find(|l| {
            l.split_whitespace()
                .nth(1)
                .map(|f| f.ends_with(name.as_str()) || name.ends_with(f) || f.replace(' ', "_") == *name)
                .unwrap_or(false)
        });
        let Some(line) = line else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("上传的 {name} 不在清单里")));
        };
        let recorded = line.split_whitespace().next().unwrap_or("");
        if recorded != sha {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("上传的 {name} 实际 sha256={sha}，清单记录 {recorded}")));
        }
        log.push(&format!("清单条目校验通过: {name} ({} 字节)", data.len()));
    }
    Ok(())
}
