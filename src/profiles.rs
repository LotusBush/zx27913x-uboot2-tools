//! Device profiles. One framework, per-model tables.
//! Source of truth mirrors profiles/*.json (verified from live dumps 2026-12-08).

pub struct Region {
    pub name: &'static str,
    pub start: u64,
    pub len: u64,
    pub write: bool,
    /// Known-good content fingerprints. Several values are allowed: a family can ship
    /// more than one factory revision, and the live device is the ground truth.
    /// Empty = no gate.
    pub factory_sha256: &'static [&'static str],
}

pub struct Profile {
    pub id: &'static str,
    /// SDK family semantics, not model semantics.
    pub family: &'static str,
    pub title: &'static str,
    pub soc: &'static str,
    pub erase_bytes: u64,
    /// MTD partition name that carries stage1/stage2/env.
    pub boot_partition: &'static str,
    pub regions: &'static [Region],
    /// Env copies (start,len) - all must be rewritten together.
    pub env_regions: &'static [(u64, u64)],
    /// Free slot area (start,len) for our dual-slot images.
    pub slot_area: (u64, u64),
    pub slots: &'static [(u64, u64)],
    pub slot_max_bytes: u64,
    /// Partitions whose content must never be erased.
    pub protected_partitions: &'static [&'static str],
    pub stage2_banner: &'static str,
    /// "crc32-le"  = stock U-Boot env: 4-byte little-endian CRC32 over the rest.
    /// "vendor-header" = header bytes are not a CRC (vendor U-Boot accepts them as-is);
    ///                    writes preserve the original header verbatim.
    pub env_format: &'static str,
    /// Hardware DRAM in MiB, forensied from the board DTB inside the firmware
    /// dumps (sg350h/skd848: memory@80000000 reg <0 0x80000000 0 0x20000000>).
    /// 0 = not forensied; the tool says so instead of inventing a number.
    pub dram_mib: u32,
    /// Flash form per model: "standard" = plain 2 MiB boot (stage2 payload or
    /// full 2 MiB image, one upload slot); "zte3m" = G7615V1 3 MiB boot with
    /// vendor blobs/zboot pair/slots (stage2 + optional slot images);
    /// "locked" = boot region never written per vendor red line.
    pub flash_form: &'static str,
    /// 按机型决定 U-Boot 写入位置（None = 旧 boot 分区 stage2 流程）
    pub uboot_target: Option<UbootTarget>,
    /// 写 U-Boot 前必须读取并核对的 BootImageNum 标记
    pub bootimagenum: Option<BootImageNumSpec>,
    /// env 引导模式（非 ZTE slot 的 legacy uImage）：写到 others 空白区并改 env bootcmd
    pub env_boot: Option<EnvBootSpec>,
    /// 旧式 /proc/mtd 签名（name,size，全部命中即可，用于无物理地址特征的老 profile）。
    pub mtd_signature: &'static [(&'static str, u64)],
    /// 物理地址特征 (offset,size)：保留分区的地址+大小，全部命中即认机型
    /// （不看分区数量、名字、/proc/mtd 顺序；原厂与 ZWRT 官方布局共用同一组）。
    pub phys_features: &'static [(u64, u64)],
    /// Vendor kernel release this profile was measured on. The family spans
    /// 4.1.25+ (ZX279131) to 4.19.136 (ZX279133), so writes demand a match.
    pub kernel_release: &'static str,
    /// 设备型号名（parameter tags TAGH0201 tag 2183 / Linux 设备名，归一化为大写
    /// ASCII 字母数字，例 "SK-D848" → "SKD848"）。非空 = 该机型按设备名识别
    /// （兄弟机型分区结构相同也能区分）；空 = 沿用旧的分区签名识别。
    pub model_names: &'static [&'static str],
    /// 上传的 loader 镜像必须包含的标识字符串（FIT description / uImage name）。
    /// 空 = 不校验。
    pub loader_marker: &'static str,
}

/// 按机型决定的 U-Boot 写入目标（原厂分区编号/名称）。
/// 例：sg350h = 原厂 mtd3 kernel0 起始 2 MiB。
#[derive(Clone, Copy)]
pub struct UbootTarget {
    /// 页面展示用的分区编号（如 "mt3"）
    pub label: &'static str,
    /// 展示用分区名（各固件布局可能不同：原厂 kernel0 / 自编 loader / 官方 ubiconcat0）
    pub partition: &'static str,
    /// 该分区内的起始偏移
    pub offset: u64,
    /// 允许写入的最大字节（含 0xFF 补齐）
    pub max_bytes: u64,
    /// 物理起始地址（跨固件布局定位用：找 offset==phys 且覆盖 max_bytes 的分区，不看名字/序号）
    pub phys: u64,
}

/// BootImageNum 标记（原厂 others 分区开头的 ASCII 文本，例：
/// "UpModeInfo=0x00000040,BootImageNum=0x00000000,DownloadState=..."）。
#[derive(Clone, Copy)]
pub struct BootImageNumSpec {
    /// 页面展示用的分区编号（如 "mt7"）
    pub label: &'static str,
    /// 展示用分区名（通常 "others"）
    pub partition: &'static str,
    /// "BootImageNum=" 所在分区内偏移
    pub offset: u64,
    /// 写 U-Boot 前必须满足的值（sg350h = 0 → A 槽 kernel0）
    pub required: u32,
    /// 物理起始地址 / 分区大小（按地址+大小定位 others，不看名字/序号）
    pub phys: u64,
    pub size: u64,
}

/// env 引导模式刷写参数（SG350H：loader 写 others(mt7) 0x4300000 1 MiB，
/// 并把 mtd1 内 env 区 0x180000..0x200000 的 bootcmd 改成从 mt7 加载）。
#[derive(Clone, Copy)]
pub struct EnvBootSpec {
    pub loader_label: &'static str,
    pub loader_partition: &'static str,
    pub loader_part_phys: u64,
    pub loader_part_size: u64,
    /// 分区内偏移（others 内 0x100000 → 物理 0x4300000）
    pub loader_offset: u64,
    pub loader_max_bytes: u64,
    pub env_label: &'static str,
    pub env_partition: &'static str,
    pub env_part_phys: u64,
    pub env_part_size: u64,
    /// 分区内偏移（boot 内 0x180000），大小 0x80000（4 块，前 4 字节 LE CRC32）
    pub env_offset: u64,
    pub env_size: u64,
    pub bootcmd: &'static str,
}

pub const SG350H: Profile = Profile {
    id: "sg350h",
    family: "zx-sdk-thirdparty",
    title: "ZTE ZXHN SG350H (ZX279133)",
    soc: "ZX279133",
    erase_bytes: 131072,
    boot_partition: "boot",
    // 2026-12-08 correction: the vendor-doc "never touch mtd1" red line belongs to
    // the KEEP-factory-boot scenario. This project ships third-party U-Boot, which
    // owns the boot region: stage1 is kept only as the mask-ROM handover loader,
    // everything from stage2 up is ours (an758x/rtl9617c do exactly this).
    regions: &[
        Region { name: "stage1", start: 0x000000, len: 0x20000, write: false, factory_sha256: &["2ddcc300c1116a019e66a3cff88c836002dd6c26ed37f11cd2b26607c3656b39"] },
        Region { name: "stage2", start: 0x020000, len: 0xB0000, write: true, factory_sha256: &["2d172097b30ff55fa3ba3068381c7f0fcfb08459aa4743525a6c9469ea1864e5"] },
        // Live device 2026-12-08: the slot area is NOT blank; the factory writes board
        // data into it. Recorded so the tool can recognise this device.
        Region { name: "slot_area", start: 0x0E0000, len: 0xA0000, write: true, factory_sha256: &["152e56baeaace51ee143f9a1b95d3b9d546cb873c259fecdbbb23ffb9d0dd22a"] },
        Region { name: "env", start: 0x180000, len: 0x80000, write: true, factory_sha256: &["03d077dc5dfc3d91bf10eccb2dc4d07c2674d12b42d3268d443166b551dde759"] },
    ],
    // Blocks 13-15 of the live dump are 128 KiB of 0x00, NOT env copies.
    env_regions: &[(0x180000, 0x20000)],
    slot_area: (0x0E0000, 0xA0000),
    slots: &[(0x0E0000, 0x40000), (0x120000, 0x40000)],
    slot_max_bytes: 0x40000,
    protected_partitions: &["whole", "parameter tags", "wlan", "GN25L95_datas", "middleware", "phoneapp0", "phoneapp1"],
    stage2_banner: "U-Boot 2021.01",
    env_format: "vendor-header",
    dram_mib: 512,
    flash_form: "uboot",
    uboot_target: Some(UbootTarget { label: "mt3", partition: "kernel0", offset: 0, max_bytes: 0x200000, phys: 0x200000 }),
    bootimagenum: Some(BootImageNumSpec { label: "mt7", partition: "others", offset: 0x16, required: 0, phys: 0x4200000, size: 0x600000 }),
    env_boot: Some(EnvBootSpec {
        loader_label: "mt7",
        loader_partition: "others",
        loader_part_phys: 0x4200000,
        loader_part_size: 0x600000,
        loader_offset: 0x100000,
        loader_max_bytes: 0x100000,
        env_label: "mt1",
        env_partition: "boot",
        env_part_phys: 0x0,
        env_part_size: 0x200000,
        env_offset: 0x180000,
        env_size: 0x80000,
        bootcmd: "nand read 0x88000000 0x4300000 0x100000; bootm 0x88000000",
    }),
    // 旧式名字签名（仅兼容展示）
    mtd_signature: &[("boot", 0x200000), ("parameter tags", 0x400000), ("kernel0", 0x2000000), ("kernel1", 0x2000000), ("others", 0x600000), ("GN25L95_datas", 0x100000)],
    // 保留分区 地址+大小 特征：原厂 15 分区 / ZWRT 官方 7 分区 / 自编 9 分区 都一致。
    // boot@0 2M；kernel1@0x2200000 32M；others(mt7, BootImageNum)@0x4200000 6M；
    // parameter tags@0x4800000 4M；GN25L95_datas@0xff00000 1M。
    phys_features: &[(0x0, 0x200000), (0x2200000, 0x2000000), (0x4200000, 0x600000), (0x4800000, 0x400000), (0xff00000, 0x100000)],
    // 同一组保留分区跨固件版本：原厂 4.19.136 / ZWRT 官方 7.3.x / 自编 7.3.7 都认，
    // 不锁定单个内核 release（内核实测值仍显示在顶栏）。
    kernel_release: "",
    // TODO(已知问题): 兄弟机型分区结构完全一样时签名识别会误判；按设备名识别
    // (paramtag 2183 / Linux model) 暂未接入，后面补。
    model_names: &[],
    loader_marker: "",
};

/// 未适配机型的通用 profile：程序照常启动、备份/查看可用，刷 U-Boot 页面显示「未适配」。
pub const GENERIC: Profile = Profile {
    id: "generic",
    family: "zx-sdk-generic",
    title: "未适配机型（通用模式／仅备份）",
    soc: "ZX27913x",
    erase_bytes: 131072,
    boot_partition: "boot",
    regions: &[],
    env_regions: &[],
    slot_area: (0, 0),
    slots: &[],
    slot_max_bytes: 0,
    protected_partitions: &[],
    stage2_banner: "",
    env_format: "vendor-header",
    dram_mib: 0,
    flash_form: "unadapted",
    uboot_target: None,
    bootimagenum: None,
    env_boot: None,
    mtd_signature: &[],
    phys_features: &[],
    kernel_release: "",
    model_names: &[],
    loader_marker: "",
};

pub const G7615V1: Profile = Profile {
    id: "g7615v1",
    family: "zte-proprietary",
    title: "ZTE ZXHN G7615V1 (ZX279132)",
    soc: "ZX279132",
    erase_bytes: 131072,
    boot_partition: "u-boot",
    regions: &[
        Region { name: "stage1", start: 0x000000, len: 0x20000, write: false, factory_sha256: &["dffb69461c41cc7b4ef498695cd189c76fd327f6c0869ba61efe2751a784a051"] },
        Region { name: "vendor_blobs", start: 0x020000, len: 0x40000, write: false, factory_sha256: &["d0e8fbb5c51558b0b597b0c61c1685afcfe3274f83d988a570479eac0d991fef"] },
        Region { name: "stage2", start: 0x060000, len: 0x40000, write: true, factory_sha256: &["ec804c26d17f47202086c9b7e53ac667db636dbce98d21fef51855147f7f7348"] },
        Region { name: "zboot_elf_pair", start: 0x140000, len: 0x80000, write: false, factory_sha256: &["5bd60ce0643ad4f04defd4fa8ed1a7a71ec890c446120dcd2848282e6d2eb15d"] },
        Region { name: "slot_area", start: 0x1C0000, len: 0xC0000, write: true, factory_sha256: &["902ab44f9b6b07c34a29958b325726ba7f6d506403335cf95a2af25e0ca1ad00"] },
        Region { name: "env", start: 0x280000, len: 0x20000, write: true, factory_sha256: &["2a59b6bafd1502460dc5d3d14bedf0bd26891e9cb68097d2dedd3196facdf672"] },
    ],
    env_regions: &[(0x280000, 0x20000)],
    slot_area: (0x1C0000, 0xC0000),
    slots: &[(0x1C0000, 0x40000), (0x220000, 0x40000)],
    slot_max_bytes: 0x40000,
    protected_partitions: &["parameter tags", "wlan", "framework", "framework1", "dbus", "others"],
    stage2_banner: "U-Boot 2016.01-rc3",
    env_format: "crc32-le",
    dram_mib: 0,
    flash_form: "zte3m",
    uboot_target: None,
    bootimagenum: None,
    env_boot: None,
    phys_features: &[],
    mtd_signature: &[("whole flash", 0x10000000), ("u-boot", 0x300000), ("others", 0x200000), ("parameter tags", 0x400000), ("wlan", 0x400000), ("usercfg", 0x800000), ("framework", 0x1000000), ("framework1", 0x1000000), ("dbus", 0x200000), ("kernel1", 0x3000000), ("kernel2", 0x3000000), ("plugin_data", 0x6800000), ("rootfs1", 0x2420000), ("rootfs2", 0x2ac0000)], // live sysinfo 2026-12-08
    kernel_release: "4.19.136", // live sysinfo 2026-12-08 (was 4.19.135)
    // TODO(已知问题): 兄弟机型签名相同会误判；按设备名识别暂未接入，后面补。
    model_names: &[],
    loader_marker: "",
};

 
pub const SKD848: Profile = Profile {
    id: "skd848",
    family: "zx-sdk-thirdparty",
    title: "SK-D848 (ZX279131)",
    soc: "ZX279131",
    erase_bytes: 131072,
    boot_partition: "u-boot",
    regions: &[
        Region { name: "stage1", start: 0x000000, len: 0x20000, write: false, factory_sha256: &["04f96e65b46eb1cbff48222a8a30c82080c9458dbe07ddce8a29f12861d37b6b"] },
        Region { name: "stage2", start: 0x020000, len: 0x40000, write: true, factory_sha256: &["bd0b2798869450eb536d4bdfb3f71fa00531ef1e2bc4476941faee0da706cb9d"] },
        Region { name: "slot_area", start: 0x060000, len: 0x120000, write: true, factory_sha256: &["e0e027a8afc7e64b5f0a7765a7a8701e8939c481024a048b954ab9dd7c8b2034"] },
        Region { name: "env", start: 0x180000, len: 0x20000, write: true, factory_sha256: &["21c04cd890bfcca6ede441163454fce011c5fb3138a29b5f72a0f76f51bd2ac2"] },
    ],
    env_regions: &[(0x180000, 0x20000)],
    slot_area: (0x060000, 0x120000),
    slots: &[(0x060000, 0x40000), (0x0A0000, 0x40000)],
    slot_max_bytes: 0x40000,
    protected_partitions: &["parameter tags", "wlan", "awifi", "middleware", "phoneapp", "phoneapp1"],
    stage2_banner: "U-Boot 2016.01-rc3+",
    env_format: "crc32-le",
    dram_mib: 512,
    flash_form: "uboot",
    // 2026-12-25 kernel-slot mode (verified on device): ZTE slot 0x1e0 + FIT
    // written to kernel0 front 2 MiB, BootImageNum=0 selects A slot.
    uboot_target: Some(UbootTarget { label: "mt3", partition: "kernel0", offset: 0, max_bytes: 0x200000, phys: 0x200000 }),
    bootimagenum: Some(BootImageNumSpec { label: "mt7", partition: "others", offset: 0x0, required: 0, phys: 0x4200000, size: 0x600000 }),
    env_boot: None,
    // Reserved physical partition geometry: same SG350H-family skeleton, but
    // last 4 MiB is awifi (0xfc00000) instead of GN25L95_datas (0xff00000).
    phys_features: &[(0x0, 0x200000), (0x2200000, 0x2000000), (0x4200000, 0x600000), (0x4800000, 0x400000), (0xfc00000, 0x400000)],
    mtd_signature: &[("whole flash", 0x10000000), ("u-boot", 0x200000), ("parameter tags", 0x400000), ("kernel0", 0x2000000), ("middleware", 0x400000), ("usercfg", 0x800000), ("kernel1", 0x2000000), ("others", 0x600000), ("wlan", 0x400000), ("phoneapp", 0x200000), ("osgi", 0x1e00000), ("plugin_data", 0x6000000), ("osgi1", 0x1e00000), ("phoneapp1", 0x200000), ("awifi", 0x400000)],
    // SKD848 factory kernel is 4.1.25+ (verified on device 2026-12-25), not 4.19.x.
    kernel_release: "4.1.25",
    // 创维系列按设备名识别：parameter tags TAGH0201 tag 2183 = "SK-D848"，
    // Linux 设备名 = "SKD848 (ZX279131)"；归一化后都是 SKD848。
    // 兄弟机型（SK-D849 等）分区结构完全一样，只有设备名不同。
    model_names: &["SKD848"],
    loader_marker: "SKD848 loader",
};

/// SK-D849 (ZX279131)：SKD848 的兄弟机型，分区结构完全一样，仅设备型号不同
/// （parameter tags TAGH0201 tag 2183 = "SK-D849"）；stage1/stage2/env 指纹
/// 来自 2026-12-28 原厂备份 /home/work/zx21973x/temp/a_backup/skd849。
pub const SKD849: Profile = Profile {
    id: "skd849",
    family: "zx-sdk-thirdparty",
    title: "SK-D849 (ZX279131)",
    soc: "ZX279131",
    erase_bytes: 131072,
    boot_partition: "u-boot",
    regions: &[
        Region { name: "stage1", start: 0x000000, len: 0x20000, write: false, factory_sha256: &["f6dee03ad21410bc2049d08266840457bcfeee78901c4b293289eca79826f098"] },
        Region { name: "stage2", start: 0x020000, len: 0x40000, write: true, factory_sha256: &["b9de370c4f1c817271cbb3ed6870ba92aa39422ed2aaf0d936a3fb66afaa0f3b"] },
        Region { name: "slot_area", start: 0x060000, len: 0x120000, write: true, factory_sha256: &["e0e027a8afc7e64b5f0a7765a7a8701e8939c481024a048b954ab9dd7c8b2034"] },
        Region { name: "env", start: 0x180000, len: 0x20000, write: true, factory_sha256: &["4ef94d359bffa89a4bf6f78a36d7c16db557628634aa730808a874948a7e4cb3"] },
    ],
    env_regions: &[(0x180000, 0x20000)],
    slot_area: (0x060000, 0x120000),
    slots: &[(0x060000, 0x40000), (0x0A0000, 0x40000)],
    slot_max_bytes: 0x40000,
    protected_partitions: &["parameter tags", "wlan", "awifi", "middleware", "phoneapp", "phoneapp1"],
    stage2_banner: "U-Boot 2016.01-rc3+",
    env_format: "crc32-le",
    dram_mib: 512,
    flash_form: "uboot",
    uboot_target: Some(UbootTarget { label: "mt3", partition: "kernel0", offset: 0, max_bytes: 0x200000, phys: 0x200000 }),
    bootimagenum: Some(BootImageNumSpec { label: "mt7", partition: "others", offset: 0x0, required: 0, phys: 0x4200000, size: 0x600000 }),
    env_boot: None,
    phys_features: &[(0x0, 0x200000), (0x2200000, 0x2000000), (0x4200000, 0x600000), (0x4800000, 0x400000), (0xfc00000, 0x400000)],
    mtd_signature: &[("whole flash", 0x10000000), ("u-boot", 0x200000), ("parameter tags", 0x400000), ("kernel0", 0x2000000), ("middleware", 0x400000), ("usercfg", 0x800000), ("kernel1", 0x2000000), ("others", 0x600000), ("wlan", 0x400000), ("phoneapp", 0x200000), ("osgi", 0x1e00000), ("plugin_data", 0x6000000), ("osgi1", 0x1e00000), ("phoneapp1", 0x200000), ("awifi", 0x400000)],
    kernel_release: "4.1.25",
    // 创维系列按设备名识别：parameter tags TAGH0201 tag 2183 = "SK-D849"。
    model_names: &["SKD849"],
    loader_marker: "SKD849 loader",
};

pub fn all() -> &'static [(&'static str, &'static Profile)] {
    &[("sg350h", &SG350H), ("g7615v1", &G7615V1), ("skd848", &SKD848), ("skd849", &SKD849), ("generic", &GENERIC)]
}

pub fn get(id: &str) -> Option<&'static Profile> {
    all().iter().find(|(k, _)| *k == id).map(|(_, p)| *p)
}
