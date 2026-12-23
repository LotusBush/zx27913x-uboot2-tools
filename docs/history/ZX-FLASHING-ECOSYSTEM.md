# 中兴 ZX279131/132/133 完整刷机生态 —— 架构与知识清单

日期：2026-12-08。目标：做成 an758x 那样的"一键备份 + 一键刷 U-Boot + Web 恢复"完整生态，
一个机型打通后其余机型照搬框架。

## 0. 自我更正（重要）

我上一条"ZX279132 是 SecBoot、stage2 签名不可替换、G7615 只能 TTL 引导"的结论**作废**。
证据：`ASDguy9527/Syzygy` 分支 `G7615V1/uboot` 提供 `g7615-install-uboot`
（991,224 B，静态 ARM64 ELF，SHA256 `173e16b9…a3de`），在原厂 root shell 直接替换
G7615 V1 的 3 MiB `mtd1`，双槽不死 U-Boot「M6.13-OPEN」，电信/联通版已实机验证。
即：**原厂 stage1 不动、stage2 可替换**。移动版未验证 → 说明存在机型/融合位差异需要指纹门禁。

## 1. 从 g7615-install-uboot 二进制里读到的机制（strings 级证据）

- 双设备访问：`open/MEMGETINFO /dev/mtd0` 校验整片几何（期望 256 MiB SPI-NAND
  `0x10000000`，erase=128 KiB，page=2048 B，读 oob）；`open mtd1 O_RDWR` 做写入。
- 门禁校验链（全部是"未识别即拒绝"）：
  - `/dev/mtd1 does not contain a recognized ZX279132 Stage 1!`
  - `/dev/mtd1 does not contain a recognized ZX279132 Stage 2 U-Boot!`（banner 前缀 `U-Boot 20`）
  - `11,984 B PSCI blob (SHA256 …) not found in Stage 2!` ← **stage2 内含固定 11,984 B 的 PSCI blob**
  - 未收录原厂版本需 `--force-unknown-s1` 显式放行。
- 槽位与围栏：`Slot A (0x1c0000)`、`Slot B (0x220000)`；`padded size exceeds 256 KiB slot`；
  `FENCE REFUSED: off=… erase_len=… not in 5-slot whitelist!` → 5 个可擦槽白名单。
- 原厂布局线索：回滚打印 `restoring Stage 2 blk4, blk3, env & M6 slots` →
  **stage2 在 128 KiB 块 3..4（0x60000..0xA0000，共 256 KiB）**，env 独立 128 KiB，
  槽 A/B 在块 14/17。与 SG350H/SK-D840N 家族（stage2=1408 KiB @0x20000、env @0x180000）**不同**。
- 写入路径：`write_pages_mtd` 逐页写 + 逐页回读，统计 `ecc_corr` / `ecc_fail`；
  `REFUSED: /dev/mtd1 has %d bad blocks (require 0/24)`。
- 物理键：`GPIO: WPS(bit4) … RESET(bit10) … WPS_LED_G(bit6)`（寄存器级 bit 已知）。
- env：128 KiB，`CRC32=0x%08x` 重算，`REFUSED: U-Boot env overflow (> 128 KiB)`。
- 载荷：内嵌 uImage，镜像名 `G7615-M6.13-OPEN`（我按 uImage 头二次解析得到的字段是自相矛盾的，
  说明该镜像头是**非标准/自定义头**，需要单独逆它的头部格式，不能按标准 uImage 解析）。

## 2. 框架分层（"一套框架，机型照搬"）

| 层 | 内容 | SoC 相关 | 机型相关 |
| --- | --- | --- | --- |
| L1 vendor stage1 (BTL) | 只做 DDR/介质选择，装载 stage2 | 每族一份，**永不改写**，用 SHA256 指纹识别 | 需指纹收录 |
| L2 我们的 U-Boot (stage2) | 串口/时钟/pinctrl/NAND/SPIFC/MAC+PHY/GPIO/PSCI + Web 恢复 | 每族一套驱动 | 槽位/几何/键位 |
| L3 安装器 stock2ubi | 预检 → 备份 → 写 → 回读 → 回滚 | 读写 ioctl 约定 | profile（分区表/指纹/槽位/GPIO） |
| L4 固件层 | ZWRT/ImmortalWrt target + 分区表预设 | 已有 | 已有 |

关键：**DDR 由 stage1 初始化，我们的 U-Boot 不需要 DDR training**；
真正的硬骨头只有三样：NAND/SPIFC 控制器、以太网 MAC+PHY、以及 stage2 里那个 **11,984 B PSCI blob**
（A53 多核上电路径）。

## 3. 知识清单（打通一个机型必须拿到的事实）

1. stage1/stage2/env 的确切块边界与长度（每个 SoC 族一份）。
2. stage2 的装载地址与入口（G7615 侧：`entry 0x81000000` 级别的证据待复核；
   SG350H 家族 stage2 链接 0x88000000）。
3. PSCI blob 的位置、格式、长度与作用（11,984 B，SHA256 固定）。
4. 原厂自定义 uImage/容器头格式（标准 uImage 解析对不上，必须逆）。
5. NAND/SPIFC 控制器寄存器与 ECC/坏块接口（ZWRT `262-mtd-zxic-denali-nand`、`180-spi-zx279133-sfc` 已有 Linux 侧实现可移植）。
6. 以太网 MAC/MDIO/PHY 初始化（ZWRT `250-mdio`、`405-net-zx279133-direct-ge`、`240-phy-serdes` 是现成参考）。
7. 时钟/pinctrl/GPIO/watchdog 寄存器（ZWRT `100-clk`、`110-pinctrl`、`120-gpio`、`140-watchdog`）。
8. 各机型只读保护区（parameter tags / wlan / GN*_datas / BBT）与写入围栏。
9. 融合位/SecBoot 情况：哪些机型可替换 stage2，哪些必须指纹放行。

## 4. 建议打通顺序

1. **参考机型 = SG350H（ZX279133）**：ZWRT 已实测、DTS/驱动齐全、非 SecBoot、
   并行 NAND 与 SPI-NAND 双载体都在同一板族，打通后覆盖 ZX279133 绝大多数机型。
2. **ZX279132（G7615V1）**：有闭源成品可作对照标本（布局/门禁思想照抄，代码自己写）。
3. **ZX279131**：拿到 stage1/stage2 边界与 UART/NAND 寄存器后套同一框架。

## 5. 与 an758x / rtl9617c 的对应关系

| an758x | 中兴对应 |
| --- | --- |
| `an758x_mtd_rw.ko` 解锁写入 | 中兴用 MTD ioctl 逐页写 + 分区 flags 检测（原厂锁定则拒绝） |
| `*-firstblock.bin` / `preloader.bin` | vendor stage1（**不动**，只识别指纹） |
| `bl31-u-boot.fip` | 我们的 stage2 U-Boot 槽镜像（双槽） |
| U-Boot 内 Web 恢复 + 重建 UBI | 同款：Web 恢复 + 分区表重建 + 只读备份 |
| `an758x-stock2ubi` 一键刷 | `zx-stock2ubi` 一键刷（profile 化） |

## 6. 风险红线

- stage1 与 env 永不擦写；只读校准区（tags/wlan/GN*_datas/BBT）永不擦写。
- 未收录指纹一律拒绝，跨机型严禁套用 mtdparts/擦写命令。
- 移动版 CMCC 未验证 → 指纹门禁 + 强制预检 + 强制整片备份。
- 任何结论前先拿实机 `uname -r` / `cat /proc/mtd` / `mtd* flags` / 串口 banner 与 stage2 SHA256。