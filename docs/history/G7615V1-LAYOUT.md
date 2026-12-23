# G7615V1 (ZX279132) 实测布局 — 来自实机分区备份

数据源：实机只读备份 `/home/work/tmp/zx27913x/g7615v1/`（2026-12-08，14:46）。
内核 `4.19.136`，aarch64，`memsize=512M`。MTD 擦除块 **128 KiB (`0x20000`)**。

## 1. 分区表（实机 `/proc/mtd`）

| mtd | 名称 | 大小 | 偏移 | flags | 定性 |
| --- | --- | --- | --- | --- | --- |
| 0 | whole flash | 0x10000000 (256 MiB) | — | 0x400 | 见 §5 的容量矛盾 |
| 1 | u-boot | 0x00300000 (3 MiB) | 0x00000000 | 0x400 | 可写 |
| 2 | others | 0x00200000 | 0x00300000 | 0x400 | 只读参考 |
| 3 | parameter tags | 0x00400000 | 0x00500000 | 0x400 | **只读** |
| 4 | wlan | 0x00400000 | 0x00900000 | 0x400 | **只读（射频校准）** |
| 5 | usercfg | 0x00800000 | 0x00D00000 | 0x400 | 配置 |
| 6 | framework | 0x01000000 | 0x01500000 | 0x400 | 只读参考 |
| 7 | framework1 | 0x01000000 | 0x02500000 | 0x400 | 只读参考 |
| 8 | dbus | 0x00200000 | 0x03500000 | 0x400 | 只读参考 |
| 9 | kernel1 | 0x03000000 | 0x03700000 | 0x400 | 双槽内核 |
| 10 | kernel2 | 0x03000000 | 0x06700000 | 0x400 | 双槽内核 |
| 11 | plugin_data | 0x06800000 | 0x09700000 | 0x400 | 数据 |
| 12 | rootfs1 | 0x02420000 | 0x0FF00000 | 0x400 | 双槽根 |
| 13 | rootfs2 | 0x02AC0000 | 0x12320000 | 0x400 | **当前根**（bootcmd `root=/dev/mtdblock13`，jffs2） |

flags 全部 `0x400` = `MTD_CAP_PPLAIN_WRITE`，**没有任何分区带 lock 位**，
即安装器的"分区被锁即拒绝"门禁在这台机上不会误伤。

## 2. mtd1 内部真实布局（按 128 KiB 块扫描，逐块 SHA256）

| 块 | 偏移 | 非FF字节 | 内容 | 处置 |
| --- | --- | --- | --- | --- |
| 0 | `0x000000` | 130297 | **stage1**，内含 `BTL` | 永不擦 |
| 1–2 | `0x020000` | 127408 / 127275 | 高熵 blob（熵 6.4/6.7，压缩或加密），含字面量 `M6`@0x201a7 | 永不擦 |
| 3–4 | `0x060000` | 129874 + 85783 | **stage2 = U-Boot 2016.01-rc3**，banner 在 `0x77298` | 我们的替换目标 |
| 5–9 | `0x0A0000` | 0 | 空闲（全 FF） | 备用 |
| 10–11 | `0x140000` | 130346 + 49606 | **AArch64 ELF（type=1 ET_REL，e_machine=0xB7，无 ph/sh，约 180 KiB）**，前有 ZTE 头（`11111111dddddddd3333333388888888` + 日期串 `2024-04-09 20:10:31`） | 永不擦 |
| 12–13 | `0x180000` | 同上，**与 10–11 完全同 SHA** | 同一 ELF 的冗余副本 | 永不擦 |
| 14–19 | `0x1C0000`..`0x26FFFF` | 0 | **空闲 = 我们的槽区**（installer 的 Slot A `0x1C0000`、Slot B `0x220000` 正落在这里） | 槽写入区 |
| 20 | `0x280000` | 131072 | **U-Boot 环境**（明文 key=value，含 `ver` / `versioninfo`） | 需重写 |
| 21–23 | `0x2A0000` | 0 | 空闲 | — |

逐区 SHA256（指纹基线，已存入 `parts/`）：

```
stage1 (blk0)            dffb69461c41cc7b4ef498695cd189c76fd327f6c0869ba61efe2751a784a051
vendor blobs (blk1-2)    d0e8fbb5c51558b0b597b0c61c1685afcfe3274f83d988a570479eac0d991fef
stage2  (blk3-4)         ec804c26d17f47202086c9b7e53ac667db636dbce98d21fef51855147f7f7348
zboot ELF 副本A/B        1da3853c6c7bbe299cae2ccd3abc6f107dda3fdbac8c6fd5ee252bfb7255dafe
env     (blk20)          2a59b6bafd1502460dc5d3d14bedf0bd26891e9cb68097d2dedd3196facdf672
整片 mtd1                88ddcca7ec60ab0e53eba52a7579a6b196e5ff717083441140abcb89bff1013d
```

## 3. 实机 env 原文（blk20）

```
baudrate=115200
bootcmd=setenv bootargs console=$(console) swiotlb=128 root=/dev/mtdblock13 ro rootfstype=jffs2
        pcie_pme=nomsi vid=91 mem=$(memsize) patch=9ef80000;bootm 0x88000240#conf@132SG;
bootdelay=1
console=ttyAMA0,115200n8
memsize=512M
ethact=eth0
ethaddr=00:41:71:00:00:50
ver=U-Boot 2016.01-rc3 (Apr 09 2024 - 19:22:31 +0800)
versioninfo=U-Boot V2.0.0P1N51 20240409201022 0x4700000 0x1 0x83 0x8f 0x540000
```

要点：
- `bootm 0x88000240#conf@132SG` → stage2 用 **FIT 的 `conf@132SG` 配置节点**，内核载入点 `0x88000240`（= `0x88000000` + 576 B 头偏移）。
- `patch=9ef80000` → 内核 cmdline 带厂商 patch 参数（ZX279132 家族特征）。
- `swiotlb=128` + `vid=91` + `pcie_pme=nomsi`：aarch64 上 512 MiB 内存、PCIe 光猫侧设备。
- stage2 内含 `bootm 0x%x#conf@132SG;` / `conf@132SG_P;` 字符串，以及 `RSA Verify OK` / `RSA Verify error!` / `magic not found` / `NotCheckSign` / `nocheck is %d` → **原厂 stage2 带签名校验，且存在名为 `nocheck` 的旁路开关**（这是"不拆机刷第三方内核"最关键的线索，需要我们实测它的触发条件）。

## 4. 内核镜像格式（结论：加密容器）

- `kernel1` 内 **没有任何** `uImage(27051956)` / `FIT(d00dfeed)` / `arm64 Image(ARM\x64)` / `zstd` 魔数。
- 头部 `999999994444444455555555aaaaaaaa` + 32 B 签名样数据，之后**整片熵 ≈ 8.0**（1 MiB 窗口 7.982）→ **加密**。
- 48 MiB 分区里非零字节 50,196,090（≈满），尾部无填充零。
- 推论：**原厂内核不可复用**。第三方固件必须由我们自己的链（槽区里的 U-Boot）引导**我们自己的内核/FIT**，
  这也解释了 installer 为什么把槽镜像做成 ≤256 KiB 的 uImage（我们自己造）。

## 5. 容量矛盾（必须现场澄清）

分区 1..13 累加到 `0x14DE0000` = **333.875 MiB**，而 `mtd0 "whole flash"` 报 **256 MiB**。
→ `mtd0` 不是整片，真实 NAND ≥ 334 MiB（极可能 512 MiB）。
installer README 说 "256 MiB SPI-NAND"，它用 `/dev/mtd0` 的 `MEMGETINFO` 校验几何；
在这台机上 `mtd0`=256 MiB，校验会**通过**，但这不代表整片是 256 MiB。
**刷写前必须用 `MEMGETINFO` 读真实 chip 几何**（installer 的 oob 读取正是为此），
并在 profile 里把"擦写白名单"限制在 mtd1 内，绝不跨 mtd。

## 6. 对生态设计的直接结论

1. **profile 已落盘**：`/home/tszg/zxwork/zx-flashkit/profiles/g7615v1.json`。
2. 写入门禁白名单 = 块 `3,4`（stage2）+ 块 `14..18`（槽）+ 块 `20`（env）。
   块 `0,1,2,10,11,12,13` 全部列入**永久保护**（stage1、厂商 blob、两份 zboot ELF）。
3. 双槽不死：写 `0x1C0000` / `0x220000` 两个 ≤256 KiB 镜像 + 改 env 的 `bootcmd` 指向槽，
   原厂 stage2 保持原样（它仍负责 `mtd read` 到 `0x88000000` 的能力，我们要复刻这个能力）。
4. 需要现场验证的问题（不改分区，只读/串口）：
   - stage1 是否校验 stage2 签名（若校验，槽方案要挂在 stage2 之后，不能替换 stage2）；
   - `nocheck` 的触发方式（env 变量？GPIO？`NotCheckSign` 的入口）；
   - 我们写的 env CRC32 格式（原厂 env 头是 4 字节标记 + 长度 + CRC，installer 说 `CRC32=0x%08x`）。
