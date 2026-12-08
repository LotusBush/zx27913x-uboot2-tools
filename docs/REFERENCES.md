# 参考仓库解剖清单（2026-12-08，全部已 clone 到 /home/work/tmp/zx27913x/refs/）

## 1. sy1989/sg350h-bootweb（开源，SG350H）
**定位**：RAM 恢复程序（uImage, load/entry 0x93000000），**不是可刷 uboot**。
放在 others 尾部 0x4300000 窗口，用原厂 uboot 的 `bootcmd` 拉起来，
网页(192.168.1.2)做整包/单槽/UBI 刷写，10 秒窗口 + Reset 3 秒进入，
`; zxboot` 兜底继续原厂启动链。**已于 2026-12-05 真机全链路验证。**

**直接可用的事实**：
- SG350H 原厂 uboot 控制台是 `ZXIC>`，有 `tftpboot/nand erase/nand write/bootm`，
  `ipaddr=192.168.1.1 serverip=192.168.1.100`，`bootdelay=1`
- `bootcmd` 写法：`nand read 0x93000000 0x4300000 0x80000; bootm 0x93000000; zxboot`
- NAND 布局雷区：`0x4200000..0x4300000`=tag 区，`0x4780000`=VID 块，不可碰
- 原厂固件 `boot=mtd1, others=mtd7`；ZWRT `boot=mtd0, others=mtd3`；
  只读锁是 DTB 控制的 MTD_WRITEABLE（`/sys/class/mtd/mtdN/flags` 看 `0x400`）
- profiles/ 里有 ZWRT 两个 svn 版本的分区表 JSON；lwip+http 全栈开源可借骨架
- 安装/回退全命令在 README（TFTP 串口法 + telnet 法）

## 2. NueXini/zx279133-stock2ubi（开源，SK-D840N）
纯只读备份工具（pbs05/an758x-stock2ubi 的移植）：/proc/mtd 发现 + :3333 网页流式下载。
内置厂商分区表（`mtdparts` 取，按大小匹配才用物理偏移）。
**与我们 v0.1 同源同思路，无新能力；备份语义可对照吸收。**

## 3. ASDguy9527/Syzygy G7615V1 分支（闭源，只发二进制）
`uboot/g7615-install-uboot`（991KiB aarch64 静态, sha256 173e16b9...）+ README。
**README 是 G7615V1 不死 uboot 全生态的成品说明书**：
- 双槽不死 uboot **M6.13-OPEN**，13MiB 出厂硬锁区(0x0..0xd00000)，尾 1MiB BBT 锁
- 分区预设 prod-single-104：kernel 12MiB@0xd00000 + rootfs 104MiB(SquashFS)
  + rootfs_data 125MiB(UBIFS) + bootmeta 1MiB（8 次失败自动进恢复页）
- 恢复页 192.168.113.1 + 内置 DHCP + 全 4 LAN 口；WPS/RESET 按住进恢复
- NAND 实机验证颗粒：W25N02KV / HYF2GQ4U / MT29F2G01
- 刷写器流程：check(只读预检) → 自动备份 mtd1 3MiB → 双槽写 → 逐页回读 → 回滚
- 电信/联通版实测，移动版未测

**已提取内置镜像**（闭源但二进制在手，用于交接契约取证，我们照契约写自己的开源版）：
`/home/work/tmp/zx27913x/tools/syzygy-m613-uimage-260896.bin`
= 标准 uImage(64B 头, BE, crc32 已对上 hdr@0x18) + 260832B 数据；
banner `U-Boot 2025.01 (Dec 06 2026 - 15:35:43 +0800) G7615-V1-M6`；
load/entry 0x81000000；内含 `192.168.%u.1` 恢复页字符串。
=> **G7615V1 第三方 uboot 交接契约 = zboot 头部(安装器合成, 1111...dd..88.. 填充+日期)
   包一个 load/entry=0x81000000 的 uImage**，与 G7615V1 dump 的 zboot_elf_pair@0x140000 结构互证。

## 我们怎么吃这些参考
- 交接契约:  syzygy 二进制(手上) + stage1 反汇编(取证中) 双向互证
- 刷写器 UX/门禁: 三个仓库的预检-备份-写-回读-回滚闭环 = 我们 v0.5 已有同款，继续对齐
- SG350H uboot 化(接管 boot 区)后，恢复页可复用 sg350h-bootweb 的 lwip/http 栈思路
- 分区布局预设直接吸收 syzygy 的 4 套方案进 pack/重建逻辑
