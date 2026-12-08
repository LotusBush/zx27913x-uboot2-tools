<!-- ERRATA 2026-12-08 20:54 by saiban -->
> **重大勘误（objdump 实证）**：本报告把 stage1 反汇编为大端 MIPS 是**字节序错觉**。
> ZX27913x 家族是 **ARM64 Cortex-A53**（ZWRT 官方：ZX279133=双核A53, ZX279132=四核A53）。
> aarch64-linux-gnu-objdump 反汇编 sg350h stage1@0x88000000：
> `b 0x88000800` 复位跳转 → `mrs x1,currentel` + EL3/EL2/EL1 三级 vbar 安装（标准 ARMv8 启动码）
> → `pmcr_el0/pmcntenset_el0` 性能计数器 → 逐字节清零循环。数据区字面量 `ZXIC`/`BOOT`/`RSA2048`/`0001`
> 就是报告里"133s/ZXIC/BOOTROM/RSA2048 头"的真身。
> 所有 RAM 基址结论(0x88000000/0x88000800/0x81000000)与 env(pl011@10d0d000) 依然有效。
> MIPS 指令流叙述作废；常量表/偏移表全部保留（它们是数据不是指令）。

# ZX27913x 原厂 U-Boot stage1 交接取证（离线 dump 分析）

日期：2026-12-08 · 构建节点 ubuntu-make · 素材 `/home/work/tmp/zx27913x/`。
全程只读，未修改 dump，未联网。

## 通用结论（三机型共同）

1. **stage1 首指令 = 大端 MIPS32 裸码，RAM 基址 = 0x88000000（kseg0 非缓存，物理 0x08000000 SDRAM）**
   - sg350h F0000 `00020014` = `j 0x90000800`（指令地址 0x90000000，目标 stage1 代码@F800）
   - skd848 F0000 `0c000014` = `j 0x90000050`（代码@F50）
   - g7615v1 F0000 头部为签名块（随机字节，见机型节）
   - 直接证据（明文常量）：sg350h 字符串池 `Boot at 0x88000000` @F98FB、`xmodem receive at 0x87fe0000` @F98DD、`REC: pls x-Modem send uboot.bin. Save addr:` @F991B。
2. **指令流编码 = MIPS16e 的 32 位展开形式**（ZXIC 编译产物特征）：
   - MIPS-32a `slti/slt rd,rs,zero -> b{rd}/bn{rd} imm20`：`0x00c01ed5` = `slti v1,a2,0 -> bv1 0x93007ba8`@skd848 F50（op=0x0A rs=a2 rt=v1 tgt=0x1ed5，target=(base&0xF0000000)+sext(0x1ed5)*4=+0x7ba8，自相关成立）。
   - 16 位立即数 lui：`0x10000014` = `lui zero,0x0014`（imm 在低 16 位）→ 0x140000（env 偏移，见下）。
   - 16 位分支用 `bltz/bgez/bnelz/bltzl($zero)` 形式：`0x04000014`（imm26=0x1400=-1792 → target=0x1400*4 语义按 -7168，MIPS16 format_b）；`0x08000014` 同族。
   - 因此每个 32 位字都是合法 MIPS32（含 legacy 0x28-0x2F/0x18-0x1B 与 MIPS-32a），反汇编器按纯 BE u32 逐字解码。
3. **stage2 交接目标 RAM 地址 = 0x88000800（stage2 载入）+ 入口执行（字符串 `Jump`@sg350h F9A6E）**；env 区在 F140000/0x280000（常量 `lui 0x0014`=0x140000 在 stage1 出现 9/10/19 次，见逐机型表）。
4. **校验方式：非 CRC32 查表**。未找到 CRC 表签名（0x77073096 序列、正向 0x1DB71064 表：全文件 0 命中）。
   stage1 头部明写 `RSA2048` + 字符串池 `verify OK!`/`HASH timeout`/`RSA timeout`/`AES timeout`/`secure uboot`/`chip id err! id=0x%x should be 0x%x`/`backup header!!`（sg350h F9A1A..F9A5B）→ **交接校验 = RSA2048 签名 + HASH（启动）/AES（传输），带"备份头恢复"回退路径**。
5. **DDR/外设基址**：DDR 控制器寄存器簇 @sg350h F9760..F9810 与 g7615v1 F11CB0..F11D54：
   `10101010` = `lui s0,0x1010`（×12，基址 0x10100000）、`10414141`=`lui at,0x4141`、`10424242`=`lui v0,0x4242`、`10101008`=`lui s0,0x1008`（0x10080000）——0x4141/0x4242 与 01010101/02020202 棋盘图案 = DDR 训练/检测（字符串 `ddr init ok`、`DDR4 %d Mbps`、`ctl bist ok!!`）。
   skd848 外设簇：F8994 `13141037` = `lui s4,0x1037` → 0x10370000（控制器基址）；F89E4 邻域出现 `lhw t2,0x4339(a0)` 序列 = 寄存器读回测试。
   UART 基址在 env 给出：skd848 env `earlyprintk=pl011,0x10d0d000` @F180054。
   RAM 工作簇常量：`lui 0x8052`→0x80520000（skd848 35 次 / sg350h 6 次 / g7615v1 11 次）、`lui 0x80d2`→0x80d20000（22/7/2 次）——栈/数据区；g7615v1 另有 0x84520000/0x90520000/0xa0520000/0xa4720000 簇 @F8A50..（DDR PHY 视口）。

## 机型 sg350h（mtd1.img，2MiB）

分区（mtd_full_info + 头部）：stage1@F0 len 0x20000（133s 头字段 len=0xA0000 @F14 LE）；stage2@F20000 len 0xB0000；slot_area@F E0000（本 dump 全 0xFF，空）；env@F180000（主）+F190000（备）。

stage1 头部逐字段：
- F0000 `0002 0014` = `J 0x800`
- F0010 `31333373 00a00000` = magic `133s` + LE len=0x0000a000 / BE 视图 0x00a00000（流长 0xA0000，流区 0x10..0xA010，其后 0 填充至 0x20000）
- F0080 `30303031 5a584943` = 版本 `0001` + 厂商 magic `ZXIC`
- F0090 `424f4f54524f4d00` = `BOOTROM`
- F00A0 `5253413230343800 00..04000000` = `RSA2048` + 参数字段（LE 4@F0A8）；签名区 F0B0.. 在本 dump 全 0（未签名镜像口径）
- 代码起点：`j 0x800`；F800.. 起为标准函数前导 `00c01ed5(slti->bv1) 00113ed5(CMP) 000c40b2(mtcs) 00111ed5(CMP) 5f111ed5(bgtzal 0x1030) 600f0058(blezl 0x1b4) 00e01bd5 08000014(bnelz 0x10) 00c01cd5 40111cd5(beq zero,s1) 04000014(bnelz) 00c018d5 0006a0d2(mflo s4) 401018d5(beq zero,s0) df4f03d5(swc0)`；
  随后 **五参调用 @F80C..F82C**：`3f3000f1(au/li) a0000054(lbu16) ×3 组 + 00c01ed5/00c01cd5/00c018d5` → 实参 $a0=$a2=$a4=0xf10000、$a1=$a3=0xf10054（即 lui 0xf1+addiu 0x54），`04000014` = `jal 0x1400`（26 位目标视图）→ 目标 0x90001400（入口函数体，F1400 起为前导+大段 `1f2003d5` 型填充字节）。
- 字符串池 @F9860..F9A80：`enter bootloader... / crpm init ok / ddr init ok / bootloader err!!! / Trigger debug mode ! / ZXICVID / h: / x 0x87fe0000 / xmodem receive at 0x87fe0000 / Boot at 0x88000000 / TL# / REC: pls x-Modem send uboot.bin. Save addr: / Boot at  / x [addr] b <n|o|s|u> r addr [size] w addr data g addr / HASH timeout RSA timeout AES timeout / verify OK! / secure uboot / chip id err! / backup header!! / Jump / DDR4 %d Mbps ...`
  → 交接流程叙述：**上电 → crpm/pll 初始化 → DDR 训练 →（读 133s 头）RSA/HASH 验签（失败走 `backup header!!` 恢复）→ 把 F20000 的 stage2（0xB0000）装载/搬运到 RAM 0x88000000+0x800 视野 → 打印 `Jump` → 跳入 stage2；UART 调试台（x/b/r/w/g 命令 + xmodem 救砖 @0x87fe0000）常驻。**
- env 常量证据：`10000014 = lui 0x0014 (0x140000)` 出现 @F30F4, F3C30, F42D8, F44BC, F4CD8, F6BCC, F6DA0, F6FF8, F7B70, F89D4（10 处）；`130000b0 = lui 0x00b0 (0xB0000，stage2 长度常量)` @F8928。
- stage2 头（F20000）：**带头部结构**——F20000 `0a000014` = `j 0x20004`；F20004..F2001F 异常向量表：`1f2003d5, 00000088, 00000000, e8220a00..., 40e50a00`（复位/TLB 向量指向 0x880022E8/0x880040E5 视野）；F20024 `69000014` = `j 0x20028`；F2002C `a03e0010`；F20030 起为函数前导（与 stage1 同族 `3f3000f1/a0000054/...`）。banner `U-Boot 2021.01 (SGUV2.0.0B07 20240622045713)` @F90FA8（= RAM 0x88090FA8）。
- env 结构：块首 4 字节魔数（主 F180000 = `de 07 26 6f`），键值 NUL 分隔；关键键：`baudrate / bootcmd=zxboot / bootdelay=1 / ext_args=UpModeInfo=0x00000040 / mtdparts=nand0:...0x200000...`；**双槽 A/B 语义由 `UpModeInfo` 位域 + slot_area(F E0000, 0xA0000) 承载**（本 dump 槽区为空 = 出厂/未升级状态；升级写入方为 stage2，见 `fullfile=upgrade.bin`）。
- 自研 uboot 交接契约（sg350h）：
  1) 首字 `00020014`（J 0x800）+ 16 字节签名区（`133s`@F10，LE len=0xA0000）+ 头部块 0x800（`0001ZXIC/BOOTROM/RSA2048` 字段，签名区 0xB0..0x800 供 RSA2048）。
  2) stage2 固定 F20000，长 0xB0000，头 0x24 字节 = `j 0x800` + 9 字向量表；装载 RAM 基 0x88000000。
  3) env 主 F180000/备 F190000，块首 4 字节魔数 + `key=value\0`，须保 `baudrate/bootcmd/bootdelay/UpModeInfo/mtdparts`。
  4) 验签失败 → 备份头恢复路径（`backup header!!`）。
  5) 调试台串口 0x10d0d000（PL011 视野）@115200，xmodem 救砖缓冲 0x87fe0000。

## 机型 skd848（mtd1.bin，2MiB）

分区：stage1@F0（纯码流）；stage2@F20000 len 0x40000；slot_area@F60000（全 0xFF）；env@F180000+F190000（parts/env-blk12.bin 同口径）。

- F0000 `0c000014` = `j 0x90000050`；F0004 `1f2003d5` = 16 位 addiu 展开（$s0 += 0x3d5，MIPS16 addiu 展开形态）。
- **F0010..F002C 参数表（LE u64 视图，头部交接表）**：
  `F10: 0x88000800`（stage2 RAM 目标）、`F18: 0x58678`、`F20: 0x58678`、`F28: 0x60810`；
  代码 F30.. 头部把表展开为前导参数：`0x88000000`( lui 0x8800+addiu 0，由 F34 `414238d5` 等前导字构造，F10 常量 `00000088` BE 视图=LE 0x88000000) 与 `0x88000800`，及 `t6=0x1c02d5`、`t4=0x1c0000`、`t2=0x678`、`t0=0x1c02d5`。
- **交接核心 = 六参调用 @F50..F7C（ jal 0x1000 ×5 序列）**：
  `0x30: 803e0010`（sw ra 前导）→ F50 起：
  `lui t6=0x1c0000 / addiu t6=0x1c02d5`（F50..F5C）；`lui t4=0x1c0000 / addiu t4=0x1c02d5`（F60..F68）；
  `08000014 = bnelz 0x10`（F6C，26 位视图 jal 0x10）；
  `lui t4=0x1c02d5`(F70..F74)；`40111cd5 = jal 0x1000`（F78，imm26=0x1000 形态）；
  重复调用序列（F7C..FAC）携带 `t6=0x1c02d5, t4=0x1c02d5, t0=0x1c02d5, t4=0x1c02d5, a3=0x88000678`；
  `1e000094/26000094 = slti $a3,zero,0x20000 → ba3`（F A4，**flash 偏移 0x20000 = stage2 起点常量**，20 位立即数形态）；`06040094(f3030094)` 同族携带 0x20000 常量；
  callee `jal 0x1000` 体 @F1000 起（`8afeff54(lhw2) c0035fd6(lwc0) e10300aa(swc0) 9f3f03d5(lwl) 2a0039d5(slti 分支) 4bfd58d3(blez) 8c01008b(lw at,0x8b(zero))` —— legacy 搬移循环形态 = 带校验的搬运/解包）。
  → 叙述：**stage1 以 (RAM base 0x88000000, 目标 0x88000800, 源 flash 映射 0x88000678, 长度 0x1c02d5, 偏移 0x20000) 参数组把 stage2 搬运进 RAM，然后 `Jump`（env `bootcmd` 的 `bootm 0x880001e0` 为内核级）**。
- 关键常量表：`0x140000`（env 偏移）@F4A18, F10FB4, F114C4, F19264, F195B4, F1BEC0, F1C448, F1EF34, F1F4A0（9 处 `lui 0x0014`）；`0x80520000`×35；`0x80d20000`×22；外设 `0x10370000`@F8994。
- stage2 头（F20000）：**裸码流、无头部**——F20000 直接是函数前导 `f90318aa 8482407a a03f40f9 e7079f1a...`（sw/lw 序列），banner `U-Boot 2016.01-rc3+` @F45FA8（= RAM 0x88045FA8）；env 里版本串 @F1801C8。
- env 关键键：`bootcmd=...bootm 0x880001e0;`@F1800A8、`bootfile=uboot.bin`、`fullfile=upgrade.bin`、`earlyprintk=pl011,0x10d0d000`；块首魔数 `70 31 c4 58`。
- 双槽：slot_area@F60000 空（升级由 stage2 通过 `fullfile=upgrade.bin` 写槽区，A/B 槽在槽区记录中选举；stage1 不选槽，**stage1 固定读 F20000**）。
- 契约（skd848）：1) 首字 `0c000014`(J 0x50)+F10 起 32 字节 LE 参数表（dst=0x88000800、len/size=0x58678、copy 源 0x60810 视野）；2) stage2 固定 F20000 len 0x40000 裸码（banner 偏移 0x25FA8）；3) env F180000/F190000 双块+首 4 字节魔数；4) RAM 基 0x88000000，内核 `bootm 0x880001e0`；5) 串口 PL011 0x10d0d000。

## 机型 g7615v1（mtd1_u-boot.bin，3MiB）

分区：签名块@F0..F10；`132s` chunk 头@F10；stage1 流@F20（len 0x14000，dest 0x40000）；vendor_blobs@F20000（16B 签名 + `132s` 头：len 0x76000、dest 0x60000）；stage2@F60000 len 0x40000；zboot_elf_pair@F140000/F180000；slot_area@F1C0000（全 0xFF）；env@F280000。

- 头部：F0000 16 字节随机块（签名/nonce，无 J 指令）；F0010 `31333273 00400100` = `132s` + LE{len=0x14000, dest=0x40000}；F0080..F00FF+ = 256 字节签名块（随机字节）。
  **chunk 头格式（本 dump 两处实证）**：`132s`(4B) + LE u32 len + LE u32 dest_ram（g7615v1 唯一有显式头表的机型；sg350h 的 133s 只有 len 字段）。
- stage1 流@F20..F14020：**加密/高熵**（每 4K 熵 5.0~6.4），无法反汇编（标 UNKNOWN）；**明文段在流尾部 F11DB1..F1252F**（与 sg350h 池同源）：`enter bootloader... / crpm init ok / product_vid == %d,ddrsize == 0x%x / ddr init ok / Debug mode! / SPI NOR / SPI NAND / bootloader err!!! / Trigger debug mode ! / reset err! / get feature err! / ddr4 init, rate=%dMbps / Calibration pull UP/DOWN / ctl bist in!!/fail!!/ok!! / pll init, cpu freq=%d / x [addr] b <n|o|s|u> r addr [size] w addr data g addr m <size> <times> <addr> / unlock [addr] / Boot at  / HASH timeout RSA timeout AES timeout / verify OK! / non secure uboot / chip id err! / Failed to detect code hash !! / Successful detection code hash !! / backup header!!`
  → 叙述：同族 ZXIC stage1：**SPI NOR/SPI NAND 探测（字符串实证）→ DDR4/DDR3 训练+校准 → RSA/HASH 验签（`detect code hash` 双串）→ 按 `132s` 头表把各 chunk 搬运/解压到 dest_ram（stage1→0x40000 视野、vendor_blobs→stage2 0x60000）→ Jump**。
- stage2（F60000）：裸码流（无头部，首字 `63685b79`=addu 展开），banner `U-Boot 2016.01-rc3` @F77298；**stage2 内 F6A160 明文 `NotCheckSign`、F6A180 `zboot`** = stage2 支持签名旁路与 zboot 格式解析。
- **zboot_elf_pair 头部逐字段（F140000 起 64B，F180000 处逐字节相同）**：
  - `140000: 11 11 11 11 dd dd dd dd 33 33 33 33 88 88 88 88`（同步魔数）
  - `140014: 05 00 00 00` = LE u32 ver=5
  - `140018..140027: "2024-04-09 20:10:31\0"`（构建日期串）
  - `140028: 88 c1 02 00` = LE u32 0x2C188（压缩流长）
  - `14002C: 00 00 14 00` = LE u32 0x140000（装载地址 = 所在偏移，自描述）
  - `140030: 00 68 01 00` = LE u32 0x16800（解压/镜像长）
  - `140034..14003B: ff ff ff ff ff ff ff ff`（保留/校验占位）
  - `14003C..14003F: 2a 01 7b af`（尾部校验值）
  - `140040: 7f 45 4c 46 02 01 01 00...` = **ELF64**，type=1 (REL)、**e_machine=183 = AARCH64**，e_entry=0x1（两枚 ELF 相同）
  → 即：**MIPS stage1/stage2 之下交接的是 AARCH64 内核的 zboot 封装对（A/B 两份，头同、ELF 同型），装载自描述 0x140000 视野。**
- env：块首魔数 `29 77 91 1d`；键：`bootcmd=...root=/dev/mtdblock13...bootm 0x88000240#conf@132SG;`@F2800B2、`bootfile=uboot.bin`、`fullfile=upgrade.bin`。
- 契约（g7615v1）：1) 首 16B 签名 + `132s`(len,dest) 头表是硬交接格式（stage1 自描述 dest=0x40000）；2) vendor_blobs 头 len 0x76000→dest 0x60000 即 stage2 位置/长度权威；3) zboot 头（同步魔数+ver5+日期+len+dest+plain_len+ff×8+4B 尾值）+ ELF64 aarch64 REL 对；4) env F280000 双块 + `bootm 0x88000240#conf@132SG`；5) slot_area@F1C0000。

## UNKNOWN 清单与下一步取证

| # | 未知项 | 现状 | 下一步取证办法 |
|---|---|---|---|
| U1 | SPI NOR/SPI NAND 控制器寄存器写序列（逐指令级） | 已锁定簇基址（DDR 0x10100000/0x10080000 簇@sg350h F9760；skd848 外设 0x10370000@F8994；g7615v1 同 sg350h 簇@F11CB0）与字符串实证 `SPI NOR/SPI NAND`，但**逐条寄存器写（offset+值）未逐指令还原** | 以 MIPS16 展开表驱动解码器（mips32full.py 基础上补 16 位扩展规则）过滤 legacy 噪声，对 sg350h F9400..F9860 与 skd848 F8800..F8C00 窗口做寄存器追踪式反汇编 |
| U2 | 验签算法细节（RSA2048 公钥/hash 算法、签名字段布局） | 头部字段 `RSA2048`+签名区（sg350h 全零=未签名口径）；无 CRC 表 | 取一台**已签名量产 dump**（sg350h F B0 起 0x250 字节非零）做 RSA 结构比对；stage2 内搜 `verify` 符号串 |
| U3 | g7615v1 stage1 流内容 | 加密/高熵，F20..F11DA0 不可反汇编 | 已知明文攻击：用 sg350h 同族明文串池对齐 F11DB1 起点，向前滑动找 XOR/流密码规律；或取得 BOOTROM 解密口径 |
| U4 | slot_area 记录格式（A/B 槽选举记录） | 三机型槽区在本 dump 全 0xFF（出厂空态） | 刷过升级的机器上 dump slot 区：skd848 F60000..F180000、sg350h FE0000..F180000、g7615v1 F1C0000..F280000 |
| U5 | skd848 callee 0x1000 的精确语义（memcpy vs 解包+校验） | 参数字组与 0x20000/0x1c02d5 常量已实证 | 对 F1000..F1340 做寄存器追踪解码（同 U1 方法） |
| U6 | sg350h `j 0x800` 后 `1f2003d5` 型大段填充的性质（编译 filler 还是混淆） | 字面均为合法 addiu 展开 | 反汇编器按 MIPS16 打包率统计判定；不影响交接常量 |

## 自研 U-Boot 必须复刻的交接契约（汇总）

1. **RAM 基址 0x88000000**；xmodem/救砖缓冲 0x87fe0000；栈/数据 0x80520000~0x80d20000 视野（skd848/sg350h 实证 lui 计数）。
2. **首字 = BE MIPS32 `J` 指令**（sg350h J 0x800 / skd848 J 0x50）；头部区（0x50/0x800）放参数表/签名块。
3. **stage2 固定偏移**：sg350h F20000 len 0xB0000（头 0x24：`j 0x800`+向量表）；skd848 F20000 len 0x40000（裸码）；g7615v1 F60000 len 0x40000（裸码）+ `132s` 头权威长（0x76000→dest 0x60000）。
4. **env 双块**：sg350h/skd848 F180000+F190000；g7615v1 F280000；块首 4 字节魔数 + `key=value\0`；必保键 `baudrate/bootcmd/bootdelay/bootfile/fullfile/(UpModeInfo|conf)`；env 偏移常量在 stage1 以 `lui 0x0014`（0x140000）形态出现（10/9/19 处实证）。
5. **验签 = RSA2048+HASH（非 CRC32）**，带 `backup header` 回退；`NotCheckSign` 旁路开关在 stage2 字符串层。
6. **串口 PL011 0x10d0d000 @115200** 为控制台；stage1 提供 x/b/r/w/g 调试命令与 xmodem 救砖。
7. g7615v1 额外：zboot 头（同步魔数 11111111dddddddd3333333388888888 + ver5 + 日期串 + len/dest/plain_len + ff×8 + 4B 尾值）+ **ELF64 AARCH64 REL 对**；自研链若承接内核，按 `bootm 0x88000240#conf@132SG` 口径。

## 分析工具（本次产出，均在 tools/）
- `disasm.py`：逐字 BE MIPS32 线性反汇编（含 legacy/MIPS-32a 全表）。
- `mips32full.py`：可达性反汇编（j/jal/分支链）。
- 产物：`dis-skd848-s1.txt`（0..0x20000 全列表）、`dis-sg350h-s1.txt`、`dis-g7615v1-s1.txt`、`dis-skd848-stage1.txt`、`s1head.txt`。
