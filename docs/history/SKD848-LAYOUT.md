# SK-D848 (ZX279131) 实测布局 — 第三台，框架同构确认

数据源：实机整片只读备份 `ubuntu-make:/home/work/tmp/zx27913x/skd848/`（2026-12-08 15:33，含 `mtd0.bin` = 256 MiB 整片）。
分区累加正好 `0x10000000`，erase 128 KiB。

## 1. 分区骨架与 SG350H 完全同构

偏移顺序：`u-boot@0x00000000`(2M) → `kernel0@0x00200000`(32M) → `kernel1@0x02200000`(32M) → `others@0x04200000`(6M) →
`parameter tags@0x04800000` → `usercfg@0x04C00000` → `middleware@0x05400000` → `wlan@0x05800000` →
`phoneapp@0x05C00000` → `phoneapp1@0x05E00000` → `osgi@0x06000000`(30M) → `osgi1@0x07E00000`(30M) →
`plugin_data@0x09C00000`(96M) → `awifi@0x0FC00000`(4M)。

与 SG350H 唯一结构差别：最后一块是 `awifi` 4 MiB（SG350H 是 `GN25L95_datas` 1 MiB），`plugin_data` 96 MiB vs 99 MiB。
**分区骨架 = 同族共用**，profile 只需换最后一块。

## 2. mtd1 `u-boot`（2 MiB，erase 128 KiB）内部布局

| 块 | 偏移 | 非FF | 内容 | 处置 |
| --- | --- | --- | --- | --- |
| 0 | `0x000000` | 127412 | **stage1**（头 `0c000014 1f2003d5 00000088…`，本机无 `BTL` 字面量）sha `04f96e65b46eb1cbff48222a8a30c82080c9458dbe07ddce8a29f12861d37b6b` | 永不擦 |
| 1–2 | `0x020000` | 127692 + 99556 | **stage2 = `U-Boot 2016.01-rc3+ (Nov 20 2021 - 14:37:49 +0800)`** banner@`0x45fa8`，sha `bd0b2798869450eb536d4bdfb3f71fa00531ef1e2bc4476941faee0da706cb9d` | 复刻/替换目标 |
| **3–11** | `0x060000`..`0x17FFFF` | 0 | **全空闲 = 1.5 MiB 槽区（三台里最大）** | 写入白名单 |
| 12 | `0x180000` | 131072 | **env 单副本** sha `21c04cd890bfcca6ede441163454fce011c5fb3138a29b5f72a0f76f51bd2ac2`（块 13–15 是 `0xFF`，**无冗余 env**） | 需重写 |

stage2 内**无** `RSA Verify` / `nocheck` / `NotCheckSign` → 无签名门禁（与 SG350H 同，和 G7615V1 相反）。

## 3. 实机 env 原文（关键行）

```
baudrate=115200
bootcmd=setenv bootargs console=ttyAMA0,115200n8   earlyprintk=pl011,0x10d0d000 swiotlb=128
        rdinit=/sbin/init flash=spi mem=$(memsize);bootm 0x880001e0;
bootdelay=2
console=ttyAMA0,115200n8
memsize=512M
ver=U-Boot 2016.01-rc3+ (Nov 20 2021 - 14:37:49 +0800)
versioninfo=U-Boot 1.0.0 20211120144244 0x200000 0x0 0x83 0x82
fwmagic=7170988f41815c913e8b662eb40bf2f3
ethaddr=34:AA:31:FE:E9:90
serverip=192.168.1.101
```

- `bootm 0x880001e0` → **无 `conf@` 配置节点**（SG350H 用 `conf@133`、G7615 用 `conf@132SG`，本机直接引导 FIT），
  载入点 `0x880001e0` = 480 B 厂商头之后，与 `kernel0` 里 FIT 落在 `0x1E0` 完全对应。
- `flash=spi` → 内核侧走 SPI-NAND；`earlyprintk=pl011,0x10d0d000` 直接给出串口基址。
- `fwmagic=<16 字节>` → 板级固件魔数（防克隆/校验），刷写与自造固件时要保留原值，**不可自造**。

## 4. 固件容器：明文（与 SG350H 同）

`kernel0` = 480 B 厂商头 + **标准 FIT @ 0x1E0**，解包得到：
`kernel_A53` gzip 3,888,773 B（load/entry `0x80080000`）、`fdt_131G` 8,531 B、`initramfs_131G` gzip 24,064,011 B。

## 5. DTB 给出的移植事实 — 与 ZX279133 大面积重合

| 节点 | ZX279131 (SK-D848) | ZX279133 (SG350H) | 结论 |
| --- | --- | --- | --- |
| 内存 | `memory@80000000` 512 MiB | 同 | **共用** |
| IRAM | `iram@0x00200000` len `0x100000` | 同 | **共用** |
| SPIFC | `spifc@0x10d0f000` len `0x40000` | 同 | **共用同一 IP 与基址** |
| MDIO | `mdio@14f01000` / `@14f02000` | 同 | **共用** |
| 串口 | `zte,pl011-uart @0x10d0d000`（okay）/ `@0x10d0e000` | lsp0 uart0-2 | **共用基址族** |
| NAND 控制器 | `nand@01080000` | `nand@01000000` | **不同基址**（profile 表项） |
| PSCI | `method = smc`，显式函数号 `cpu_on=0xc4000003`、`cpu_off=0x84000002`、`cpu_suspend=0xc4000001`、`sys_reset=0x84000009` | `entry-method = arm,psci` | 131 直接把函数号写出来了，可直接用于我们的 PSCI/blob 设计 |
| 中断控制器 | `interrupt-controller@00500000` | — | 机型表项 |
| 外设 | `pp@18000000 zte,zx279131-pp`、`dwmmc0@0x08980000` | — | 机型表项 |

**结论：131/133 的 UART + SPIFC + MDIO + IRAM + 内存图完全一致，只有 NAND 控制器基址与中断控制器不同。**
自研 stage2 的驱动层可以完全共用，profile 只需提供 `nand_base` / `intc_base` 差异项——用户说的"一套框架、其余照搬"在字节层被证实。

## 6. 三台机对照（profile 差异一览）

| 项 | SG350H (133) | SK-D848 (131) | G7615V1 (132) |
| --- | --- | --- | --- |
| boot 分区 | 2 MiB | 2 MiB | 3 MiB |
| stage2 | `0x020000` 704 KiB / 2021.01 | `0x020000` 256 KiB / 2016.01-rc3+ | `0x060000` 256 KiB / 2016.01-rc3 |
| 空闲槽区 | `0x0E0000` 640 KiB | `0x060000` **1.5 MiB** | `0x1C0000` 768 KiB |
| env | `0x180000` 主 + 3 备份 | `0x180000` 单副本 | `0x280000` 单副本 |
| 签名门禁 | 无 | 无 | 有 |
| 固件容器 | 明文 FIT@0x1E0 | 明文 FIT@0x1E0 | 加密（不可复用） |
| 额外保护区 | — | — | blk1-2 blob、blk10-13 双份 ELF |
| 启动 | `zxboot` → `conf@133` | `bootm 0x880001e0` | `bootm …#conf@132SG` |
| 整片 | 256 MiB | 256 MiB | 分区累加 333.875 MiB（需 MEMGETINFO 核实） |
