# 中兴 ZX279133 / ZX279132 OpenWrt 与 U-Boot 生态评估

日期：2026-12-08（北京时间）
目标设备：SG350H（ZX279133）、G7615v1（ZX279132 四核，SecBoot）

## 1. 仓库定位

| 仓库 | 角色 | 关键事实 |
| --- | --- | --- |
| fxfall/ZWRT | 主系统项目 | ImmortalWrt 25.12.1 + Linux 7.3.7；12 机型；SG350H/SR1010/HX5/SK-D840N/F7005 已实测；G7615 仅 initramfs，明确写着“分区待 webuboot 方案定型” |
| woodnaonly/zx279133-ponwrt-build | 构建仓 + bootweb | SK-D840N 常驻 bootweb（native241）2026-11-05 实机验收；含 backup/install_image/nand_gate/resident_image |
| cnjn/zx279133_npu | NPU 研究 + 原厂工具 | stock busybox / SSH / OTA / fwslot，原厂侧信息源 |
| OYang66/zte-sr7410-openwrt | SR7410 整机项目 | SSH 免拆刷机 + 双槽；**增强版原厂 U-Boot（DHCP/ARP/TFTP rescue）通过 1.5MiB stage2 二进制 patch 实现**（DIFF.json + UBOOT-B-PREFIX-QUALIFIED.bin） |
| jsntit/Actions-OpenWrt-ZWRT | CI | ZWRT 自动构建 |
| sy1989/sg350h-bootweb | SG350H Web 恢复 | RAM 运行（0x93000000），装到 others 尾部 0x4300000，bootcmd 链式引导；2026-12-05 真机全链路通过 |
| NueXini/zx279133-stock2ubi | an758x-stock2ubi 的中兴移植 | **仅备份半部**，只读，硬编码 SK-D840N，原厂 4.19.136 |
| pbs05/an758x-stock2ubi | 参考工具 | Rust；/proc/mtd 发现 + 流式备份 + BL2/FIP 写入 + 内置 an758x_mtd_rw.ko + 内核 5.4.55 检查 + 自动重启 |
| pbs05/uboot-an758x | 参考 Web U-Boot | AN7581/7583 完整 U-Boot + TF-A，13 机型，双语 Web 恢复；有 preloader/firstblock + bl31-u-boot.fip 完整链路 |
| lyq1996/rtl9617c-uboot | 参考 Web U-Boot | U-Boot 2026.07 完整源码移植 RTL9617C，8 机型，web failsafe；说明“真 Web U-Boot”需要 SoC 级源码支持 |

## 2. 启动链（已确认事实）

- 前级 BTL（stage1）：NAND 0x0，128 KiB。负责 DDR/启动介质选择，NAND 分支把 Flash 0x20000、长度 0x180000 交给 stage2。
- stage2 U-Boot：
  - SG350H / SK-D840N 家族：0x20000 起，1408 KiB（0x160000），链接地址 0x88000000；env 在 0x180000（128 KiB）；boot 尾部 0x1A0000..0x200000 保留。
  - G7615（ZX279132）：u-boot 分区 3 MiB @0x0，**签名容器 + SecBoot**；原厂 U-Boot 2016.01-rc3；bootcmd 由 bootzpon/do_settings 每次冷启动自愈，但不清除自定义宏变量。
  - 版本族：2016.01-rc3（ZX279132）、2021.01-svn308776/svn358069（SG350H/SK-D840N）、2021.01（SR7410）。
- 启动介质双载体：zxic,boot-ctrl（0x10e10170[1:0]）=1 并行 NAND / =3 SPI-NAND。
- ZWRT 新内核装载地址 0x80200000；G7615 必须 64-bit FIT + conf@132SG，否则 do_sync exception。

## 3. 关键结论

### 3.1 an758x-stock2ubi 能否改成中兴“一键备份”
能，且风险低：
- 只读路径（/proc/mtd + /dev/mtdN|mtdblockN 流式读）与 SoC 无关，任何原厂内核都能跑。
- 已有 zx279133-stock2ubi 是雏形，但只覆盖 SK-D840N 且硬编码偏移。
- 需要补：按机型 profile（SG350H 原厂 14 分区 / G7615 分区表）、物理偏移表、内核版本检查改为机型允许列表或 `--ignore-kernel-version`、整片 + 分区双模式、SHA256 清单、/api/partitions。
- 实机只需 `uname -r` 与 `cat /proc/mtd` 两条命令即可锁定 profile。

### 3.2 能否一键装 Web U-Boot
分机型：
- SG350H：**可以**。bootweb 已有真机验证；安装 = 备份 → 写 others 尾部 0x4300000 → 追加 bootcmd。前提是 `others` 可写（`/sys/class/mtd/mtdN/flags & 0x400`）；原厂锁定固件不可写时只能 TTL 或先刷解锁 DTB。
- G7615v1：**备份可以，写入不行**。u-boot/others 均为签名只读；stage2 不能改；可行路径只有 TTL+TFTP 引导 initramfs，或保存自定义宏变量（do_settings 不清除）手动 `run` 一个 RAM bootweb。没有免拆持久化方案。
- 真正的“替换 U-Boot”：不可行（短期）。原因：ZTE 未公开 ZX279133/ZX279132 U-Boot/ATF 源码；缺少 DDR 后 stage2 板级驱动（Denali NAND/SPIFC、以太网 MAC、PHY、pinctrl）；ZX279132/AV5 等 SecBoot 机型校验签名容器。lyq1996 能做 RTL9617C 是因为 Realtek 有完整 SoC 源码支持。

### 3.3 推荐的“Web U-Boot”路线
不是重写上游 U-Boot，而是把 bootweb 产品化：
1. 统一 payload（C + lwIP），一套代码多机型 profile；
2. 三种落地：SG350H = others + bootcmd；SK-D840N = 常驻 stage2 patch；G7615 = RAM-only/TTL；
3. 一个安装器（Rust，改编 an758x-stock2ubi）：先强制整片备份，再按 profile 写入并回读校验。

## 4. 建议实施顺序

1. 先做只读“一件（键）备份”工具：SG350H + G7615 profile，真机验证。
2. 再做 SG350H 一键安装 bootweb（含可写检测与拒绝路径）。
3. 把 G7615 的 RAM bootweb 做出来（TTL/TFTP 或自定义宏变量入口）。
4. 真正的 stage2 级 Web U-Boot 只在非 SecBoot 机型评估；SecBoot 机型不立项。

## 5. 待实机确认
- SG350H 原厂 `uname -r`、`cat /proc/mtd`、mtd0/mtdN flags。
- G7615v1 原厂 `uname -r`、`cat /proc/mtd`、u-boot/others flags、env 读写工具可用性。
- 两台机器的 U-Boot banner 与 stage2 SHA256（决定 bootweb profile 是否可直接复用）。