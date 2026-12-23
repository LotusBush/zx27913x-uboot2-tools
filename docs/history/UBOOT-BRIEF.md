# zx27913x-uboot 板块知识基线（2026-12-08 整理）

## 机型与 boot 区事实（全部离线 dump 取证）

| 机型 | SoC | boot 分区 | DRAM(DTB) | 原厂内核 | stage2 banner | env 格式 |
|---|---|---|---|---|---|---|
| SK-D848 | ZX279131 | u-boot 2MiB | 512 MiB | 4.1.25+ | U-Boot 2016.01-rc3+ | crc32-le |
| SG350H | ZX279133 | boot 2MiB | 512 MiB | 4.19.136 | U-Boot 2021.01 | vendor-header (`de 07 26 6f`) |
| G7615V1 | ZX279132 | u-boot 3MiB | 未取证(可用388MiB) | 4.19.136 | U-Boot 2016.01-rc3 | crc32-le |

## boot 区内部布局（区域表见 profiles/*.json）
- 共性：**stage1(0x0,128KiB)= mask-ROM 交接装载头** → stage2 → slot 区 → env。
- 项目定位：**做第三方 uboot = 接管 boot 区**；唯一保留物是 stage1（ROM 只认它），
  stage2 起全归我们。原厂文档"mtd1 永不写"红线属于"不换 uboot"场景，与本板块无关。
- 双槽：双 kernel 分区（A/B 槽）由 uboot 选择，B 槽原厂镜像=天然防砖兜底。
- G7615V1 已被 Syzygy（ASDguy9527）证明 stage2 可替换（闭源打补丁路线）；
  我们做开源自研版（ZX279133 首发）。

## 参考生态（骨架照此，不抄名字）
- pbs05/an758x-stock2ubi：单二进制 + :3333 网页 + 指纹门禁 + 整写 bootloader
- lyq1996/rtl9617c-migration-tools：preserves_device 逐字节自洽校验、
  fuse 绑定件(BL2/BL31)保留、BL33 任意换；内嵌 .ko 解锁只读 MTD
- 刷成功 uboot 后：web recovery（192.168.x.1 救砖页）+ 重建 UBI/刷系统都是 uboot 生态的事

## 刷写工具（板块一，已完成）
zx27913x-uboot-tools v0.5.5：自动识别机型(mtd 签名+stage1 指纹)→ 裸跑进 3333 网页；
①备份(逐分区/区域下载) → 弹窗确认 → ②按机型表单刷 uboot（standard=单口2MiB整镜像；
zte3m=G7615V1 stage2+槽）；preserves_device 门禁（已知板+厂商区逐字节自洽+U-Boot 标志）；
pack=ZXB1 机型头打包。Gitea: jieme/zx-flashkit。

## uboot 板块任务分解
1. **stage1 交接取证**（完成 2026-12-08，见 docs/stage1-findings.md + docs/REFERENCES.md）：
   stage1=BE MIPS32 裸码@RAM 0x88000000 → 校验(RSA2048+HASH,backup header 兜底)
   → stage2 载入 0x88000800。sg350h stage2@0x20000 带 0x24 头(j 0x800);skd848 stage2
   @0x20000 纯裸码(u64 参数字组 dst/len/copy);g7615v1 stage1 密文流(UNKNOWN),
   vendor_blobs→stage2@0x60000,zboot_elf_pair@0x140000/0x180000=双槽 uImage 对。
   Syzygy M6.13-OPEN 实测契约:zboot 头包 uImage,load/entry 0x81000000,crc32 对上。
2. U-Boot 移植基线（2026-12-08 定案）：**主线 U-Boot v2025.01 + aarch64-linux-gnu 13.3 工具链**
   (Syzygy 实证 2025.01 可跑)。**SoC=ARM64 Cortex-A53**(勘误:非 MIPS)。
   硬件事实(SG350H DTB 取证): DRAM 0x80000000+512MiB; stage1@0x88000000(ARMv8,
   EL检测+vbar); NAND=**Denali**控制器 zxic,zx-denali-nand reg 0x1000000+data 0x1080000
   (mainline 有 denali 驱动); 串口 PL011 0x10d0d000/0x10d0e000; mdio@14f01000/0x14f02000;
   wdt@14f09000; efuse@14f11000; cpu 双核A53 OPP 500M-1.8G。
3. 与刷写工具对接：产物过 ZXB1 pack 门禁 → 网页刷入 → B 槽兜底验证 → 逐步替换 B 槽。
4. 全程从 dump 离线推导；设备只做一次性验证；写 boot 前必须全备份。

## 红线（本板块真实存在的）
- stage1 区永不写（ROM 交接件，写坏=只能编程器）。
- 校准/参数分区（parameter tags, wlan, GN25L95_datas, framework*, dbus, others）不碰。
- 一切从 dump 验证后再生成镜像；发布走 nginx 8090 北京时间目录；三端同步(本地/Gitea/GitHub)。
