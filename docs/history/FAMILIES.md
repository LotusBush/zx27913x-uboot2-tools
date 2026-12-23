# 族划分：ZX279131/132/133 生态的真实分界线是 SDK 族，不是机型

用户事实（2026-12-08）：**SK-D848（创维）、SG350H（星网锐捷）以及大量机型都是第三方厂家用中兴对外 SDK 做的；
G7615V1 是中兴自家产品，用的不是那套对外 SDK。**

这条线在我们的实机测量里每一条都成立：

| 可测证据 | `zx-sdk-thirdparty`（SK-D848 / SG350H …） | `zte-proprietary`（G7615V1） |
| --- | --- | --- |
| 固件容器 | 明文：480/512 B 厂商头 + **标准 FIT@`0x1E0`**，可解包、可自造 | **加密容器**（无 uImage/FIT/arm64 Image/zstd 魔数，整片熵≈8.0） |
| stage2 签名门禁 | **无** `RSA Verify` / `nocheck` / `NotCheckSign` 字符串 | **有**：`RSA Verify OK` / `RSA Verify error!` / `magic not found` / `NotCheckSign` / `nocheck is %d` |
| 额外厂商区 | 无 | `blk1-2` 高熵 blob + `blk10-13` 两份相同 AArch64 `ET_REL` ELF（zboot 对偶） |
| boot 分区 | 2 MiB，env `0x180000`（SG350H 有 3 份冗余副本，SK-D848 无） | 3 MiB，env `0x280000` 单份 |
| 启动链 | `bootm 0x880001e0`（131，直导 FIT）/ `bootcmd=zxboot` → `conf@133`（133） | `bootm 0x88000240#conf@132SG` |
| 外设地址 | `spifc@0x10d0f000`、`mdio@14f01000`+`@14f02000`、`zte,pl011-uart@0x10d0d000`、`iram@0x00200000`、`memory@80000000` 512 MiB 全部一致 | 同族不同布局 |
| NAND 控制器 | 131 `nand@01080000` / 133 `nand@01000000` | （本机走 SPI-NAND，另表） |
| 板级魔数 | SK-D848 env 有 `fwmagic=<16B>`（防克隆） | `vid=91` 走 bootargs |

## 对工程的直接含义

1. **profile 两级化**：`family` 决定"语义"（容器是否明文、有无签名门禁、是否必须走厂商 zboot），
   `机型` 决定"几何"（分区表、stage1/stage2/env/槽区偏移、env 副本数、保护分区）。
   代码里 `Profile.family` 已落地：`zx-sdk-thirdparty` = sg350h + skd848；`zte-proprietary` = g7615v1。
2. **打通顺序**：第三方 SDK 族优先（明文容器 + 无签名门禁 + 大空闲槽区），
   一次打通即覆盖创维/星网锐捷/…一大片机型；`zte-proprietary` 单独立一条线（要处理签名旁路与加密容器，
   且原厂内核不可复用）。
3. **新机型接入成本** = 一次只读备份 + 一次 `probe/check` + 填一张几何表（分区/stage1-2/env/槽区/保护表），
   族语义不用重复实现。
4. **风险边界**：`zte-proprietary` 的写入策略必须比第三方族更保守（原厂有签名链与 zboot 对偶区，
   一旦破坏只能靠串口恢复）。
