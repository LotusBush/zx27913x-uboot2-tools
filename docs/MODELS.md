# 机型支持与刷入模式（当前实现，2026-12-23）

所有机型共用同一个静态二进制 + 同一套 profile 驱动框架；每个机型的差异只落在独立数据表：

- `src/profiles.rs`：`Profile`（识别特征、物理定位、门控、SG350H 的 `uboot_target`/`bootimagenum`/`env_boot`）
- `src/env_tmpl_install.rs`：**env 模板模式**独立机型表（G7615V1；整块写 env 模板 + 写 loader 槽）
- `win-helper/src/main.rs`：`WinModel` 表（Windows 助手的 profile / 特权密码 / loader 候选 / detect 函数）

新增机型规则见 [ADDING-MODEL.md](ADDING-MODEL.md)。

## 支持状态

| 机型 | profile | 识别 | 备份 | 刷入 |
|---|---|---|---|---|
| ZTE ZXHN SG350H (ZX279133) | `sg350h` | 5 项保留分区物理地址+大小 + others 开头 `BootImageNum=` | ✅ Web / Windows 助手 | ✅ kernel 槽 / env 引导 双模式（实机验证） |
| ZTE ZXHN G7615V1 (ZX279132) | `g7615v1` | 原厂 mtd 分区名+大小签名 | ✅ Web / Windows 助手 | ✅ env 模板模式（2026-12-23 实机验证） |
| SK-D848 (ZX279131) | `skd848` | 5 项保留分区物理地址+大小（boot@0 2M、kernel1@0x2200000 32M、others@0x4200000 6M、parameter tags@0x4800000 4M、awifi@0xfc00000 4M） | ✅ Web / Windows 助手 | ✅ kernel 槽模式（2026-12-25 完成工具适配；loader 见 zx27913x-uboot2 发布页） |
| SK-D849 (ZX279131) | `skd849` | 5 项保留分区物理地址+大小（同 SK-D848：boot@0 2M、kernel1@0x2200000 32M、others@0x4200000 6M、parameter tags@0x4800000 4M、awifi@0xfc00000 4M） | ✅ Web / Windows 助手（工具侧） | ✅ kernel 槽模式（2026-12-28 完成工具适配；loader 待实机验证） |
| 未识别设备 | `generic` | 兜底 | ✅ | ❌ |

---

## SG350H (ZX279133)

### 识别（`phys_features`，与分区名/数量/顺序无关）

| 保留分区 | 物理地址 | 大小 |
|---|---|---|
| boot | 0x00000000 | 2 MiB |
| kernel1 | 0x02200000 | 32 MiB |
| others | 0x04200000 | 6 MiB |
| parameter tags | 0x04800000 | 4 MiB |
| GN25L95_datas | 0x0ff00000 | 1 MiB |

5 项全部命中 + `others` 开头存在 ASCII `BootImageNum=`。`/proc/mtd` 编号顺序不是物理顺序，工具只认 `/sys/class/mtd/mtdN/offset` + `size`。

### 刷入模式（按镜像头自动判断）

| 镜像 | 模式 | 写入位置 | 额外动作 |
|---|---|---|---|
| ZTE slot：`0x99999999 44444444 55555555 aaaaaaaa` + FIT `d00dfeed@0x1e0`（≤ 2 MiB，`sg350h_loader_slot.bin`，自用不公开） | kernel 槽模式 | 物理 0x200000 起 2 MiB（kernel0 / mt3 / ZWRT 布局的 loader / ubiconcat0 前 2 MiB） | 写前读 others(mt7) 的 `BootImageNum`（物理 0x4200000，分区内偏移 0x16）：不为 0 则原地改成 0 并读回复核 |
| legacy uImage `27 05 19 56`（≤ 1 MiB，`sg350h_loader_env.bin`，公开推荐） | env 引导模式 | others(mt7) 分区内 0x100000 → 物理 0x4300000 起 1 MiB | 不动 BootImageNum；改写 boot(mtd1) 内 env 区（offset 0x180000，512 KiB，前 4 字节 LE CRC32）的 `bootcmd` 为 `nand read 0x88000000 0x4300000 0x100000; bootm 0x88000000`，读回校验 CRC 与 bootcmd |

env 模式前提：Linux 下 `others` 与 `boot` env 区可写。ZWRT 官方 DTS 把它们标成 read-only 时会明确拒绝并提示改用 loader Web「更新 U-Boot」或回原厂固件。

## G7615V1 (ZX279132)

原厂内核 4.19.136；分区 14 个（whole/u-boot 3M/others 2M/parameter tags 4M/wlan 4M/usercfg 8M/framework 16M/framework1 16M/dbus 2M/kernel1 48M/kernel2 48M/plugin_data 104M/rootfs1/rootfs2）。布局原始取证在 `history/G7615V1-LAYOUT.md`。

### 刷入：env 模板模式（`src/env_tmpl_install.rs` 独立表）

原厂加密 U-Boot 读明文 env 块（0x280000，128 KiB）里的 `bootcmd` 决定启动，因此只需：

1. **loader 写 others 槽**：`others`(mt2，物理 0x300000，2 MiB) 分区内 offset 0x20000 → 物理 **0x320000**，写入 1.9 MiB（`0x1e0000`，0xFF 补齐）；镜像为 legacy uImage，`≤ 0xaa800`（`g7615_loader.uImage`，实测 111012 B）。
2. **env 块整块写模板**：`u-boot`(mt1，物理 0x0，3 MiB) 分区内 offset **0x280000**，128 KiB 整块 = loader 内嵌模板（809 B 头 + 0xFF 填充）。头 4 字节是**整块 0xFF 填充后的 CRC32**（`0x314ba83b`），工具写前校验、写后读回校验 CRC 与 bootcmd：
   ```
   mw.l 0x8c000000 0; nand read 0x8e000000 0x320000 0xaa800; bootm 0x8e000000; setenv bootargs; bootm 0x8c000000; run bootcmd_orig
   ```
   （含 `bootcmd_orig` 回退原厂系统；loader 每次启动也会把同一模板写回 env 块。）

不写内核槽、不碰 `BootImageNum`、不碰 parameter tags/wlan 等保留区。

### 原厂 Linux 的两个坑（工具已处理）

- **mtdblock 写被拒**：`/dev/mtdblockN` 的 O_RDWR 打开可以成功，但 `pwrite` 返回 `EPERM (os error 1)`；
  工具改为用 `/dev/mtdN` 字符节点写（pwrite，不支持再 lseek+write）；MEMERASE ioctl 也走字符节点。
  若整个分区仍只读，会回退 `mtd0 whole` 按绝对物理地址重试。
- **mtdblock 读缓存过期**：通过字符节点写入后，`/dev/mtdblockN` 的页缓存不会失效，读回是旧数据
  （表现为 `readback mismatch`）。工具记录每块是否经字符节点写入，若是则**用字符节点读回校验**（`Mtd::read_fresh`）。
- **备份读速**：`/dev/mtdblockN` 页读约 0.7–0.8 MB/s；`/dev/mtdN` 字符设备实测 **2.5–3.0 MB/s**
  （mtd0 256 MiB 84.5 s）。Windows 助手的 `stream-out` 与 Web 备份都走 `/dev/mtdN`。

### 验证记录（2026-12-23）

- Web 页（`serve`）上传 `g7615_loader.uImage` → `loader 已写入 mt2（others）…` → `env 模板已写入 mt1（u-boot）…` → 重启由 env bootcmd 引导进 loader 菜单。用户实机确认“好了可以了”。
- 备份：全部 14 分区、589.9 MiB，mtd0 3.0 MB/s、其余 2.1–3.0 MB/s。
- Windows 助手：识别 `g7615v1`（u-boot 3M + kernel1 48M/dbus 2M）→ 上传 → `flash-uboot --profile g7615v1` → 重启。

### 公开 loader

`zx27913x-uboot2` 发布页的 `g7615_loader.uImage`（111012 B，SHA256 `f7af50305a7c928e6e23d6d779d7303428ba3efadddbf9150fae2473d277c4ad`）；改名为 `g7615_loader.uImage` 放进 Windows 助手同目录即可。

## generic（未识别机型）

兜底 profile：随机型识别失败（如 `serve` 无 /proc/mtd）时用于开放备份页；`flash_form == "unadapted"`，任何刷入都在入口被拒绝，只读操作不受影响。

## SKD848 (ZX279131)

原厂内核 4.19.135，512 MiB DRAM，256 MiB SPI NAND。SKD848 **只走 kernel 槽模式**（env 模式已证不可行；启动时原厂会自动修复 env，工具不写 env）。

### 识别（`phys_features`）

| 保留分区 | 物理地址 | 大小 |
|---|---|---|
| boot | 0x00000000 | 2 MiB |
| kernel1 | 0x02200000 | 32 MiB |
| others | 0x04200000 | 6 MiB |
| parameter tags | 0x04800000 | 4 MiB |
| awifi | 0x0fc00000 | 4 MiB |

与 SG350H 的区别：末项是 `awifi` 4 MiB @0xfc00000（SG350H 是 `GN25L95_datas` 1 MiB @0xff00000），互不误判。

### 刷入（kernel 槽模式，`uboot_target` + `bootimagenum`）

- 镜像：`skd848_loader_slot.bin`（ZTE slot 头 `0x99999999...` + FIT `d00dfeed@0x1e0`，≤ 2 MiB）
- 写入：物理 **0x200000** 起 2 MiB（kernel0 / mt3），0xFF 补齐，逐块读回校验
- 写前核对 `others`(mt7，物理 0x4200000，分区内偏移 **0x0**) 的 `BootImageNum=`；不为 `0x00000000` 时原地改写为 0 并读回复核
- Windows 助手：独立 `detect_skd848` + `WinModel` 追加项，特权密码 `aDm8H%MdA`，loader 候选 `skd848_loader_slot.bin` / `skd848_loader.bin` / `loader.uImage`

## SKD849 (ZX279131)

SK-D849 是 SK-D848 的兄弟机型：同 ZX279131、同 512 MiB DRAM、同分区布局，区别是 **256 MiB 并行 NAND**（Toshiba TC58NVG1S3H / ID `98 da 90 15`，SKD848 是 SPI-NAND）。**只走 kernel 槽模式**。

### 识别（按设备名，不按分区签名）

兄弟机型分区结构完全一样，不能用 5 项保留分区物理地址区分，按设备名识别：
- 首选 parameter tags（TAGH0201 tag 2183 = `SK-D849`）；失败再读 Linux 设备名（含 `SKD849`）。
- `model_names = ["SKD849"]`，归一化后匹配（`SK-D849` / `SKD849 (ZX279131)` / `zte,skd849` → `SKD849`）。
- 数据取自原厂备份 `/home/work/zx21973x/temp/a_backup/skd849/backup/SKYWA88F4F6D/`：
  u-boot 分区（mtd1）各区域 sha256 与 `src/profiles.rs` 中的 `factory_sha256` 一致。

| 保留分区 | 物理地址 | 大小 |
|---|---|---|
| boot | 0x00000000 | 2 MiB |
| kernel1 | 0x02200000 | 32 MiB |
| others | 0x04200000 | 6 MiB |
| parameter tags | 0x04800000 | 4 MiB |
| awifi | 0x0fc00000 | 4 MiB |

### 刷入（kernel 槽模式，`uboot_target` + `bootimagenum`）

- 镜像：`skd849_loader_slot.bin`（ZTE slot 头 `0x99999999...` + FIT `d00dfeed@0x1e0`，≤ 2 MiB，可含 `SKD849 loader` 标识）
- 写入：物理 **0x200000** 起 2 MiB（kernel0 / mt3），0xFF 补齐，逐块读回校验
- 写前核对 `others`(mt7，物理 0x4200000，分区内偏移 **0x0**) 的 `BootImageNum=`；不为 `0x00000000` 时原地改写为 0 并读回复核
- loader 机身标识门控：`SKD849 loader`（用 `SKD848 loader` 会拒绝）
- Windows 助手：独立 `detect_skd849` + `WinModel` 追加项，特权密码 `aDm8H%MdA`，loader 候选 `skd849_loader_slot.bin` / `skd849_loader.bin` / `loader.uImage`
- 原厂 u-boot env `ethaddr=00:41:71:00:00:50`（u-boot 环境仅作记录，工具不改 env）
