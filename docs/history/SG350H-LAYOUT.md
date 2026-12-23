# SG350H (ZX279133) 实测布局 + 与 G7615V1 (ZX279132) 的同/异

数据源：实机**整片**只读备份 `ubuntu-make:/home/work/tmp/zx27913x/sg350h/`（2026-12-08 15:00，含 `mtd0.img` = 256 MiB 整片）。
内核 `Linux zxic 4.19.136 #2 SMP Jun 22 2024 aarch64`。

## 1. 分区表（按真实偏移重排，累加正好 0x10000000）

`/proc/mtd` 的列出顺序是**注册顺序**，不等于偏移顺序。用 env 里的 `mtdparts` 与 DTB `part@256` 对齐后的真实布局：

| 偏移 | 大小 | 名称 (mtd) | 定性 |
| --- | --- | --- | --- |
| 0x00000000 | 0x00200000 | boot (1) | 引导，我们的目标 |
| 0x00200000 | 0x02000000 | kernel0 (3) | 内核槽0 |
| 0x02200000 | 0x02000000 | kernel1 (6) | 内核槽1 |
| 0x04200000 | 0x00600000 | others (7) | 升级状态区（`UpModeInfo/BootImageNum/DownloadState` 文本） |
| 0x04800000 | 0x00400000 | parameter tags (2) | **只读** |
| 0x04C00000 | 0x00800000 | usercfg (5) | 配置 |
| 0x05400000 | 0x00400000 | middleware (4) | 只读参考 |
| 0x05800000 | 0x00400000 | wlan (8) | **只读（射频校准）** |
| 0x05C00000 | 0x00200000 | phoneapp0 (9) | 只读参考 |
| 0x05E00000 | 0x00200000 | phoneapp1 (13) | 只读参考 |
| 0x06000000 | 0x01E00000 | osgi0 (10) | 厂商系统 |
| 0x07E00000 | 0x01E00000 | osgi1 (12) | 厂商系统 |
| 0x09C00000 | 0x06300000 | plugin_data (11) | 数据 |
| 0x0FF00000 | 0x00100000 | GN25L95_datas (14) | **只读（光模块/板级数据）** |

flags 全 `0x400`（MTD_CAP_PPLAIN_WRITE），**无任何 lock 位**；`mtd0 "whole"` = 真整片 256 MiB。

## 2. mtd1 `boot`（2 MiB，erase 128 KiB）内部布局

| 块 | 偏移 | 非FF | 内容 | 处置 |
| --- | --- | --- | --- | --- |
| 0 | `0x000000` | 130413 | **stage1**（头 `00020014…` + ASCII `133s`@0x0C，`BTL`@0x990f）sha `2ddcc300c1116a019e66a3cff88c836002dd6c26ed37f11cd2b26607c3656b39` | 永不擦 |
| 1–6 | `0x020000`..`0x0CFFFF` | 126811/129164/128012/129856/130903/**70814** | **stage2 = `U-Boot 2021.01 (Jun 22 2024)`**，banner@`0x90fa8`；env 里版本串 `U-Boot SGUV2.0.0B07 20240622045713 0x200000 0x0 0x83 0x83`；区域 sha `2d172097b30ff55fa3ba3068381c7f0fcfb08459aa4743525a6c9469ea1864e5` | 复刻/参照对象 |
| 7–11 | `0x0E0000`..`0x17FFFF` | 0 | **全空闲 640 KiB = 我们的槽区**（双 256 KiB 槽 + 余量） | 写入白名单 |
| 12 | `0x180000` | 131072 | **env 主副本** sha `0daf6be6c24d4c504be965b7e17ffedc784c6cd46fb375c11a5dca8b2bc16f3d` | 需重写 |
| 13–15 | `0x1A0000`/`0x1C0000`/`0x1E0000` | 131072 | **env 三份完全相同的备份** sha `fa43239bcee7b97ca62f007cc68487560a39e19f74f3dde7486db3f98df8e471` | 需同步重写 |

env 原文要点：`bootcmd=zxboot`（厂商自定义命令）、`bootargs=console=ttyAMA0,115200n8 rdinit=/sbin/init … UpModeInfo=0x00000040`、
`ethaddr=00:29:47:00:00:32`、`mtdids=nand0=nand0`、`fdtcontroladdr=9f635fc0`。

**SG350H 的 stage2 里完全没有 `RSA Verify` / `nocheck` / `NotCheckSign` 字符串** → 无签名门禁，与"SG350H 非 SecBoot"吻合；
G7615V1 的 stage2 才有那套签名逻辑。这是两台机器在"能不能直接换 stage2"上的本质差别。

## 3. 固件容器：SG350H 明文，G7615 加密（决定性差别）

SG350H `kernel0`：512 B 厂商头（`999999994444444455555555aaaaaaaa` + `V1.3.1`）+ **标准 FIT @ 0x1E0**，已完整解包：

| FIT 镜像 | 压缩 | 大小 | load/entry |
| --- | --- | --- | --- |
| `kernel@133` | gzip | 4,773,817 B（解压 10,602,504 B，arm64 Image，magic@0x38） | `0x80080000` |
| `fdt@133` + `fdt@product1_133` / `product3_133` / `00080002` / `00080003` / `00080030` | none | 44,426–44,573 B | `0x82000000` |
| `initramfs@133` | LZMA | 18,217,845 B | — |

`Linux version 4.19.136 (root@workStation) (gcc 5.3.1 Buildroot 2017.05) #2 SMP Jun 22 2024`。

G7615V1 `kernel1/kernel2`：**无 uImage/FIT/arm64 Image/zstd 魔数，整片熵≈8.0 = 加密**，不可解包复用。

## 4. 从 SG350H 厂商 DTB 里直接拿到的移植事实（fdt@133，sha `07b2e554f07a628b…3568`）

- `model = "ZTE 133"`，`compatible = "zte,133"`
- `memory@80000000` = 512 MiB；`iram@0x00200000` len `0x100000`（`zte,iram`，1 MiB 内部 RAM）
- CPU：2 核（cpu id 5、6），`idle-states` 用 `entry-method = "arm,psci"`，suspend 参数 `0x00010000` / `0x01010000`
  → **我们要提供的 PSCI 就是这一族调用约定**（G7615 侧对应那 11,984 B PSCI blob）
- 存储控制器：`nand@01000000`（并行 NAND，基础 DTB 里 `status="disabled"`；clocks `nand/nand_x/ecc`，`resets=<0x2c 1> top-reset`，`bbt-use-ram`，`max-banks=1`，`nand-ecc-strength-mask=0x00300000`）
  `spifc@0x10d0f000` len `0x40000`（`zxic,zx-spifc`，clock `wclk`，`spi-max-frequency=0x07735940`，子节点 `spi-flash@0` = `spi-nand`，`0x0632ea00`）
  → 同一块基础 DTB 用 `product1/product3` 覆盖层选并行 NAND 或 SPI-NAND，**这正是"一个 SoC 族、机型照搬"的机制本体**
- 网络：`mdio@14f01000`、`mdio@14f02000`
- 时钟树：`top_fixed(osc25m, osc50m_clk)`、`top_pll(2000m / lsp_2000m / 1376m / fpp_2500m)`、
  `lsp0_clk{timer0,uart0-2,spifc}`、`lsp1_clk{mdio0-1,i2c0-1,ssp0-1,zsi0-1,isi0-1}`
- `chosen` 带**两套分区表**：`part@256`（本机 15 分区）与 `part@128`（8 分区精简版：whole/boot/param/kern0/kern1/usercfg/others/wlan/gn25l95）
  → 同族 128 MiB 变体的分区模板直接现成

## 5. 机型 profile 已落盘

- `/home/tszg/zxwork/zx-flashkit/profiles/sg350h.json`
- `/home/tszg/zxwork/zx-flashkit/profiles/g7615v1.json`

## 6. 两机型对照（框架 = 同，profile = 异）

| 项 | SG350H (ZX279133) | G7615V1 (ZX279132) |
| --- | --- | --- |
| mtd1 名称/大小 | boot / 2 MiB | u-boot / 3 MiB |
| erase | 128 KiB | 128 KiB |
| stage1 | blk0 @0x000000 | blk0 @0x000000 |
| stage2 | blk1–6 @`0x020000`（704 KiB），U-Boot **2021.01** | blk3–4 @`0x060000`（256 KiB），U-Boot **2016.01-rc3** |
| 签名门禁 | **无** | 有（`RSA Verify` / `NotCheckSign` / `nocheck`） |
| 空闲槽区 | blk7–11 @`0x0E0000`，640 KiB | blk14–19 @`0x1C0000`，768 KiB |
| env | 主 @`0x180000` + **3 份备份** @`0x1A0000/1C0000/1E0000` | 单份 @`0x280000` |
| 厂商额外区 | — | blk1–2 高熵 blob、blk10–13 两份 AArch64 ELF（永不擦） |
| 固件容器 | **明文 FIT @0x1E0，可解包** | **加密容器，不可复用** |
| 启动方式 | `bootcmd=zxboot`（厂商命令） | `bootm 0x88000240#conf@132SG` |
| 配置节点名 | `conf@133` | `conf@132SG` |
| 整片 | 256 MiB（mtd0=整片） | 分区累加 333.875 MiB（mtd0 报 256 MiB，需 MEMGETINFO 核实） |

## 7. 立刻可执行的两条硬事实

1. SG350H 有 **640 KiB 全空闲块**在 `boot` 分区里（blk7–11，实测全 `0xFF`），双 256 KiB 槽绰绰有余，
   且 env 有 4 份副本 → 刷 env 必须 4 份一起写，否则原厂会拿备份覆盖回来。
2. SG350H 的 vendor DTB 已在手（含 NAND/SPIFC/MDIO/时钟/PSCI 全部寄存器地址），
   这意味着**自研 stage2 U-Boot 需要的硬件知识已经齐了**，不需要猜。
