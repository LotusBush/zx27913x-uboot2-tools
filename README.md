# zx27913x-uboot2-tools

ZTE ZX279131/132/133（当前实机验证：SG350H / ZX279133）**不拆机、在原厂固件 Linux 下**
一键备份分区 + 刷入第三方 U-Boot 的工具。

- 单个静态 aarch64（musl）可执行文件，**无任何外部依赖**（不装包、不加载内核模块），只用 libc 与通用 MTD 接口，可跨不同 Linux 内核（4.19 / 7.3 实测）运行。
- **只读优先**：先备份，再写；所有写入都有格式校验、地址校验、BootImageNum 门禁、逐块擦写 + 读回校验。
- **profile 驱动**：按机型决定 U-Boot 写到哪、BootImageNum 在哪；其他机型加 profile 即可。
- 启动不做机型门控：不能识别的机型也能正常打开页面做备份，只禁用「刷入 U-Boot」。

## 使用（3 步）

1. 电脑下载 `zx27913x-uboot-tools`（原厂设备通常无外网，用 **U 盘**或 **TFTP** 传到设备 `/tmp/zx`），然后执行（不带参数）：

   ```sh
   chmod +x /tmp/zx          # 任意名字，示例用 /tmp/zx
   /tmp/zx                   # 自动识别机型 + 启动 Web，监听 0.0.0.0:3333
   ```

   终端会打印识别结果（机型 / 内核 / 保留分区特征命中情况）。

2. 浏览器打开 `http://<设备IP>:3333/`，默认在 **① 备份** 页。
   逐分区「下载」（建议全部保存），或切到「区域」页下载 boot 内偏移分区。

3. 点 **下一步** → 确认已完成备份 → 进入 **② 刷入 U-Boot**：
   - 上传 U-Boot 镜像（SG350H 用 zwrt-uboot2 的 loader 镜像，**按镜像头自动判断模式**）：
     - **env 引导模式（公开发布版 `sg350h_loader_env.bin`）**：非 ZTE slot 头的 U-Boot legacy uImage（magic `27 05 19 56`，≤ 1 MiB）→ 写 others(mt7) `0x4300000` 起 1 MiB，并把 mtd1 env 的 `bootcmd` 改成 `nand read 0x88000000 0x4300000 0x100000; bootm 0x88000000`；不动 BootImageNum；
     - **kernel 槽模式（自用 `sg350h_loader_slot.bin`）**：ZTE slot 头（`0x99999999 44444444 55555555 aaaaaaaa` + FIT `d00dfeed@0x1e0`，≤ 2 MiB）→ 写 `0x200000` 起 2 MiB，写前把 `BootImageNum` 归零。
   - 输入确认词 `FLASH` → 点「开始刷写」；
   - 日志会显示镜像校验、模式判断、BootImageNum 读取/改写或 env bootcmd 更新、逐块擦写与读回结果。

   页面顶部会实时显示当前 `BootImageNum` 实测值。

## SG350H 刷写流程做了什么

工具按上传镜像的头自动判断引导模式：

| 镜像头 | 模式 | 写入位置 | 额外动作 |
|---|---|---|---|
| `0x99999999 44444444 55555555 aaaaaaaa` + FIT@0x1e0（`sg350h_loader_slot.bin`） | kernel 槽模式（自用） | 物理 **0x200000** 起 2 MiB（kernel0 / mt3 / loader / 官方 ubiconcat0 前 2 MiB） | 写前读取 `BootImageNum`，不为 0 原地改为 `0x00000000` |
| U-Boot legacy uImage `27 05 19 56`（`g7615_loader.uImage`，G7615V1） | env 模板模式（G7615V1） | loader 写 `others(mt2)` 内偏移 `0x20000` → 物理 **0x320000** 起 1.9 MiB（0x1e0000）；env 块（`u-boot(mt1)` 内 `0x280000`，128 KiB）整块写 loader 内嵌明文模板（`bootcmd: mw.l 0x8c000000 0; nand read 0x8e000000 0x320000 0xaa800; bootm 0x8e000000; ... run bootcmd_orig`，头 4 字节整块 CRC32 读回校验） |
| U-Boot legacy uImage `27 05 19 56`（`sg350h_loader_env.bin`） | env 引导模式（公开发布） | others(mt7) 内偏移 `0x100000` → 物理 **0x4300000** 起 1 MiB | 不动 `BootImageNum`；改写 mtd1 `0x180000` 的 env 区 512 KiB：替换 `bootcmd` 为 `nand read 0x88000000 0x4300000 0x100000; bootm 0x88000000`（重算前 4 字节小端 CRC32 并读回校验） |

> **env 模式的前提**：Linux 下需要 `others(mt7)` 与 `boot(mtd1)` 的 env 区都可写（MTD_WRITEABLE）。原厂固件满足；ZWRT 布局里 `others`/`boot` 常被 DTS 标成 `read-only`（例如 others=mtd4 的 8 分区布局），工具只调用通用 MTD 接口、不加载内核模块，无法绕过内核的只读保护，会明确报“只读分区”而不写入。此时请在已运行的 loader Web 恢复页（`http://192.168.0.1/` →「更新 U-Boot」）上传 `sg350h_loader_env.bin`，loader 直接写裸 NAND，不受 Linux DTS 只读限制；或回原厂固件后再用本工具。

**kernel 槽模式写入位置**：物理地址 **0x200000** 起 2 MiB（原厂分区表里叫 `kernel0` / mt3；ZWRT 布局里叫
`loader`；ZWRT 官方布局里叫 `ubiconcat0` 的前 2 MiB）。按物理地址+大小定位，不依赖分区名或索引。

**刷写前门禁**：

| 检查 | 说明 |
|---|---|
| U-Boot 镜像格式 | ZTE slot 头 + FIT `d00dfeed@0x1e0`，`0x1e4 ≤ 大小 ≤ 2 MiB` |
| `BootImageNum` | 读 `others`（mt7，物理 0x4200000，6 MiB）偏移 0x16 的 `BootImageNum=0xXXXXXXXX` 文本；**必须等于 0** 才允许写 U-Boot |
| BootImageNum 自动归零 | 不为 0 时原地改写为 `0x00000000`（只替换那 8 位十六进制，其它字节如 `ZXICVID` 原样保留；读首擦除块→改值→擦写→读回复核），无需上传 mt7 镜像 |
| 目标权限 | 目标分区必须是可写 MTD（`flags` 有 `MTD_WRITEABLE`）；只读分区直接拒绝并给出原因（不绕过内核） |
| 写入 + 校验 | 按 128 KiB 擦除块擦除 → 0xFF 补齐写入 2 MiB → 逐块读回校验；任一步失败立即报错 |

`others`（mt7）**未加密**：6 MiB 中仅约 132 字节非 0xFF，开头就是明文状态文本
（`UpModeInfo=...,BootImageNum=0x00000000,DownloadState=...`），所以可安全原地改值。

## 机型识别（物理地址+大小，不看分区数量/顺序/名字）

SG350H 的识别特征是三个固件布局（原厂 15 分区、ZWRT 官方 7 分区、自编 ZWRT 9 分区）都相同的
**保留分区物理地址+大小**（取 `/sys/class/mtd/mtdN/offset` 与 `size`）：

| 保留分区 | 物理地址 | 大小 |
|---|---|---|
| boot | 0x00000000 | 2 MiB |
| kernel1 | 0x02200000 | 32 MiB |
| others（mt7） | 0x04200000 | 6 MiB |
| parameter tags | 0x04800000 | 4 MiB |
| GN25L95_datas | 0x0ff00000 | 1 MiB |

5 项全部命中 + `others` 开头含 ASCII `BootImageNum=` → 识别为 `sg350h`。

注意：**`/proc/mtd` 的编号顺序不是物理顺序**（例如原厂 `parameter tags` 排在 mtd2，物理地址却是
0x4800000）。工具只认地址+大小。

## 只读分区说明

若设备 DTS 把目标分区设成 `read-only`（`flags` 无 `MTD_WRITEABLE`，如自编译 ZWRT 的
`loader`/`others`），Linux 内核会拒绝写打开，工具会返回明确错误：

> 拒绝: mt3（loader，mtd1）是只读分区（DTS read-only，flags 无 MTD_WRITEABLE），Linux 下无法写入；请用 U-Boot Web recovery 更新，或使用可写该分区的固件布局。

原厂固件与 ZWRT 官方固件的 `kernel0` 可写，可正常刷入。（不需要为自己的固件改 DTS；工具定位是
原厂/ZWRT 官方固件免拆机刷 U-Boot。）

## 命令行参考

```text
zx27913x-uboot-tools                       # 裸执行 = 自动识别 + serve（web 3333）
zx27913x-uboot-tools sysinfo               # 打印识别结果、机型头、实测分区表(offset/size)
zx27913x-uboot-tools info    [--profile id]# 分区/受保护区域状态（只读）
zx27913x-uboot-tools probe                 # 列出所有 mtd 的字符/块设备与 flags（只读）
zx27913x-uboot-tools backup  --out <dir> [--only mtd0,mtd1,...]   # 备份到目录
zx27913x-uboot-tools hash    --profile id  # stage 区域 sha256（只读）
zx27913x-uboot-tools env-dump / env-set    # 环境变量读取/写入（旧流程）
zx27913x-uboot-tools serve   [--listen 0.0.0.0:3333] [--staging-dir /var/tmp/zx-stage]
zx27913x-uboot-tools flash   --confirm FLASH --base <boot备份> [--stage2 ...]  # 旧流程
zx27913x-uboot-tools pack    --model <id> --stage2 <raw.bin> --out <packed.bin>
```

`--profile` 可选，不传时自动识别。可用 profile：`sg350h`、`g7615v1`、`skd848`、`generic`。

## profile 字段（适配新机型）

| 字段 | 含义 |
|---|---|
| `phys_features: &[(offset, size)]` | 机型识别用的保留分区地址+大小，必须全部命中 |
| `uboot_target: { label, partition, offset, max_bytes, phys }` | U-Boot 写入目标；`phys` 是物理起始地址（跨布局定位），`max_bytes` 一般 2 MiB |
| `bootimagenum: { label, partition, offset, required, phys, size }` | BootImageNum 标记位置（物理地址+分区大小+分区内偏移）与要求值 |
| `bootimagenum` 内容特征 | 该分区开头必须存在 ASCII `BootImageNum=`，否则不认该 profile |

其他字段（regions/slots/env 等）沿用旧流程，详见 `src/profiles.rs`。

## 构建

```sh
# 需要 Rust + aarch64-unknown-linux-musl target
cargo build --release --target aarch64-unknown-linux-musl
# 产物：target/aarch64-unknown-linux-musl/release/zx27913x-uboot-tools（~561 KB，静态、stripped）
cargo test --lib     # 单元测试
```

## 目录

```
src/main.rs       入口/子命令
src/web.rs        Web UI + 刷 U-Boot 流程（上传/校验/BootImageNum/擦写读回）
src/detect.rs     机型识别（物理地址特征 + BootImageNum 内容 + stage1 指纹）
src/profiles.rs   机型 profile 表（运行时数据源）
src/mtd.rs        通用 MTD 读写（/proc/mtd、/sys/class/mtd、/dev/mtdN、/dev/mtdblockN）
src/ops.rs        备份/区域写入/校验
src/env.rs        环境变量读写
src/index.html    Web 页面
profiles/*.json   实测布局取证记录（历史）
docs/             早期调研/架构文档（历史取证）
```

## Windows Telnet 一键刷机助手

仓库 `win-helper/` 是一个 Windows 单文件 GUI 工具（Rust + 原生 Win32，无第三方依赖，x86_64 exe 约 321 KB）：

- 界面：IP / 端口 / 用户名 / 密码 输入框，状态窗口实时打印步骤与设备信息，按钮「一键刷入zx27913x-uboot2引导」。
- 登录后自动判断是否特权模式（提示符 `#` 为 root，`$` 为普通用户）：非特权时先读取设备信息判断机型，再按机型用固定特权密码 `su` 提权（SG350H：`aDm8H%MdA`）后再继续刷入。
- 原理：Telnet 登录设备 Linux → 读取 `/proc/mtd`、`/proc/cmdline`、device-tree model 自动判断机型 → 取同目录对应机型 loader 固件 → 注入 1.5 KB 接收器 `zx_recv`（printf 注入）→ 电脑出站 TCP 18089 推送 `zx27913x-uboot-tools`（aarch64 静态）和 loader（带 CRC32 校验）→ 执行 `zx27913x-uboot-tools flash-uboot --profile <机型> --image /tmp/zxloader --confirm FLASH` → 读回校验 → 自动重启。
- 同目录文件：`zx27913x-uboot2-helper.exe`、`zx27913x-uboot-tools`，以及**自行获取的对应机型 loader**（工具是通用的，发布包不打包任何机型的 loader；SG350H 的 `sg350h_loader_env.bin` 在 `zx27913x-uboot2` 的发布页，kernel 槽自用可选 `sg350h_loader_slot.bin`）。
- 目前支持 SG350H（ZX279133）；G7615V1 等机型需在 Linux 工具 profiles 中补 `uboot_target` 后自动复用。
- 构建（Linux 交叉编译）：`PATH=/home/work/toolchains/mingw64/usr/bin:$PATH CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=/home/work/toolchains/mingw64/usr/bin/x86_64-w64-mingw32-gcc cargo build --release --target x86_64-pc-windows-gnu --manifest-path win-helper/Cargo.toml`。

Linux 工具同时新增非交互子命令（供 Windows 助手调用）：

```text
zx27913x-uboot-tools flash-uboot --profile sg350h --image <loader> --confirm FLASH
```

按镜像头自动判断：ZTE slot 头 → kernel 槽模式（BootImageNum 归零 + 写 0x200000）；legacy uImage → env 引导模式（写 others 0x4300000 + 改 mtd1 env bootcmd + CRC 读回校验）。

详见 [docs/ADDING-MODEL.md](docs/ADDING-MODEL.md)：新增机型只追加独立机型表数据，禁止修改旧机型分支/常量；含回归门槛。

## 版本

- **v1.3.12**（2026-12-23）：修复 mtdchar 写入后的 readback mismatch——写入走 char 节点时读回也走 char 节点（mtdblock 页缓存不知道 char 写入，会返回旧数据）；env 读回同理。
- **v1.3.11**（2026-12-23·废弃）：构建失败版，已撤。
修复 mtdchar 写入后的 readback mismatch——写入走 char 节点时读回也走 char 节点（mtdblock 页缓存不知道 char 写入，会返回旧数据）；env 读回同理。
- **v1.3.10**（2026-12-23）：G7615 写入 EPERM 真因处理——`/dev/mtdblockN` 写入返回 EPERM（只读型 mtdblock）时自动改用 `/dev/mtdN` 字符节点写（pwrite，失败再 lseek+write）；整个分区写入仍 EPERM 时回退 `mtd0 whole` 绝对地址重试。
- **v1.3.9**（2026-12-23）：G7615 写入 EPERM 处理——`Mtd::open` 错误带路径/分区/flags 上下文；`/dev/mtdblockN` O_RDWR 被拒时回退用 `/dev/mtdN` 字符设备读写；目标分区只读时回退 `mtd0 whole` 按绝对物理地址写入；擦除/写入错误带偏移。
- **v1.3.8**（2026-12-23）：备份回传改用 `/dev/mtdN` 字符设备读取（优先，与 Web 备份路径一致；无则退回 `/dev/mtdblockN`），解决 G7615 上经 mtdblock 4KB 分页读只有 ~0.8 MB/s 的问题。
- **v1.3.7**（2026-12-23）：备份速度优化与可观测性——`stream-out` 设备端 1 MiB 块 + 4 MiB SO_SNDBUF/TCP_NODELAY；Windows 助手收端 1 MiB 块 + 4 MiB SO_RCVBUF；每个分区日志输出 MB/s 与耗时，备份结束输出总量/平均速率。
- **v1.3.6**（2026-12-23）：Web 界面（`serve`）同步支持 G7615V1：刷写页只显示一个「U-Boot loader 镜像」上传框（`uboot.bin`），走 env 模板模式（others 0x320000 + env 0x280000 整块模板），不再显示旧的 stage2/槽 A/槽 B 表单。
- **v1.3.5**（2026-12-23）：`flash-uboot` 新增 G7615V1（ZX279132）env 模板装载（独立机型表 `src/env_tmpl_install.rs`，不改 SG350H 字段）：legacy uImage loader 写 `others` 0x320000 槽 + `u-boot` env 块 0x280000 整块模板；Windows 助手 g7615v1 机型表现可直接刷入（loader 文件名 `g7615_loader.uImage`）。
- **v1.3.4**（2026-12-23）：通用工具发布包不再打包 `sg350h_loader_env.bin`（任何机型的 loader 都不随包分发，用户按机型自行获取并放到程序同目录）。
- **v1.3.3**（2026-12-23）：备份目录去掉时间戳，直接用设备名（`backup\<profile>\`，如 `backup\sg350h\`），重复备份直接覆盖同名文件。
- **v1.3.2**（2026-12-23）：修复“先备份再刷入”时备份收尾误删 `/tmp/zxtools` 与 `/tmp/zx_recv` 导致后续上传 loader 卡住/失败；备份后刷入复用已上传工具（keep_tmp），单按钮备份仍清理。
- **v1.3.1**（2026-12-23）：规范化多机型隔离——Windows 助手改为 `MODELS` 独立机型表（profile/标题/特权密码/loader 候选/专属 detect 函数），公共流程零机型分支；新增 `docs/ADDING-MODEL.md` SOP；新增 SG350H profile 契约回归测试（13 项）。
- **v1.3.0**（2026-12-23）：Windows 助手新增「一键备份分区」按钮（备份全部 MTD 分区到 exe 同目录 `backup\<时间戳>\`，文件 `mtdN-分区名.bin` + `backup.txt`）；点击「一键刷入」先弹出询问框：是=先备份再刷入，否=直接刷入，取消=停止；Linux 工具新增 `stream-out --port <p> --file <path>` 供设备端流式发送分区。
- **v1.2.2**（2026-12-23）：修复 Windows 助手登录误判——登录横幅含 `ln: /lib/libjli.so: Permission denied` 时不再被当成认证失败（仅匹配 incorrect / login failed / authentication failure / access denied）；密码框保持明文。
- **v1.2.1**（2026-12-23）：Windows 助手支持非特权 Telnet 会话（`~ $`）：自动读取设备信息判断机型后按机型固定特权密码 `su` 提权（SG350H `aDm8H%MdA`）；修正提示符匹配（`~ $`/`~ #` 无尾随空格）与提权后提示符判定。
- **v1.2.0**（2026-12-23）：新增 Windows Telnet 一键刷机助手（`zx27913x-uboot2-helper.exe`，单文件 GUI，原生 Win32 无依赖）；Linux 工具新增 `flash-uboot` 非交互子命令（复用 kernel 槽 / env 引导双模式自动判断），供 Windows 助手 Telnet 推送后执行。
- **v1.1.0**（2026-12-23）：SG350H 双引导模式自动识别刷入。镜像头为 ZTE slot → 原 kernel 槽流程（BootImageNum 归零 + 写 0x200000）；非 ZTE slot（U-Boot legacy uImage）→ 新增 env 引导模式流程（写 others 0x4300000 1 MiB + 改写 mtd1 env bootcmd 并 CRC 读回校验）。
- **v1.0.0**（2026-12-19）：SG350H 原厂固件实测通过；物理地址+大小机型识别；统一 `sg350h` profile（原厂 / ZWRT 官方 / 自编 ZWRT 布局通用）；BootImageNum 自动原地归零；启动不设门控、未适配机型仍可备份。

## 许可

GPL-2.0-only。
