# zx27913x-uboot2-tools

ZTE ZX279131/132/133（ZX27913x）**原厂固件 Linux 下免拆机**备份分区 + 刷入
[zx27913x-uboot2](../zx27913x-uboot2) standalone loader 的工具集。

- **单文件静态 aarch64（musl）**，无外部依赖（不装包、不加载内核模块），只用 libc + 通用 MTD 接口，跨 4.19 / 7.3 内核实测可用。
- **只读优先**：写入前有镜像校验、物理地址定位、BootImageNum 门禁、逐块擦写 + 读回校验。
- **profile 驱动 + 独立机型表**：新增机型只追加数据，不改旧机型条目/常量（见 [docs/ADDING-MODEL.md](docs/ADDING-MODEL.md)）。
- 启动不做识别门控：未识别机型也能打开 Web 页面做只读备份，只禁用刷入。

> 当前支持状态、各机型写入位置与实机验证记录：[docs/MODELS.md](docs/MODELS.md)；文档索引：[docs/README.md](docs/README.md)。

## 支持机型（2026-12-23）

| 机型 | profile | loader 文件（自行放到同目录） | 刷入模式 | 状态 |
|---|---|---|---|---|
| ZXHN SG350H (ZX279133) | `sg350h` | `sg350h_loader_env.bin`（公开 env 模式）/ `sg350h_loader_slot.bin`（kernel 槽，自用） | legacy uImage → env 引导模式；ZTE slot → kernel 槽模式 | ✅ 实机验证 |
| ZXHN G7615V1 (ZX279132) | `g7615v1` | `g7615_loader.uImage` | legacy uImage → env 模板模式（others 0x320000 + env 0x280000 整块模板） | ✅ 实机验证（2026-12-23） |
| SK-D848 (ZX279131) | `skd848` | `skd848_loader_slot.bin` | kernel 槽模式（ZTE slot + FIT → kernel0 前 2 MiB） | ✅ 实机验证；按 **parameter tags TAGH0201 型号**（失败再读 Linux 设备名）识别 |
| SK-D849 (ZX279131) | `skd849` | `skd849_loader_slot.bin` | kernel 槽模式（ZTE slot + FIT → kernel0 前 2 MiB） | 初版（2026-12-28）；按 parameter tags 型号（`SK-D849`）识别；loader 待实机验证 |
| 未识别设备 | `generic` | — | 未适配 | 仅备份 |

工具是通用的：**发布包不打包任何机型的 loader**；loader 从 `zx27913x-uboot2` 发布页获取。

> 已知问题（待补）：SG350H / G7615V1 仍是按分区签名识别，兄弟机型分区结构完全一样时会误判；按设备名（parameter tags / Linux model）识别的改造已接入 SKD848 / SKD849，SG350H / G7615V1 后面补。
>
> SKD848 / SKD849 的刷写门控：`flash-uboot` 先核对自动识别机型与 `--profile` 一致；kernel 槽镜像还必须含对应机型标识（`SKD848 loader` / `SKD849 loader`），防止把兄弟机型 loader 刷进来。

## 组件

1. **Linux 工具** `zx27913x-uboot-tools`：单文件静态 aarch64 可执行文件（`src/`）。
2. **Windows 单文件 GUI 助手** `win-helper/`：Rust + 原生 Win32，无第三方依赖（exe ~363 KB），通过 Telnet 自动登录设备、识别机型、上传工具与 loader、一键刷入 / 一键备份。

## 快速开始

### A. Linux Web 界面（设备上运行）

1. 把 `zx27913x-uboot-tools` 传到设备并执行（无参数 = 自动识别机型 + 启动 Web，监听 `0.0.0.0:3333`）：

   ```sh
   chmod +x /tmp/zx
   /tmp/zx                # 或 /tmp/zx serve [--listen 0.0.0.0:3333]
   ```

2. 浏览器打开 `http://<设备IP>:3333/`：
   - **① 备份**：逐分区下载（`/dev/mtdN` 读取，原厂 G7615 实测 2.5–3.0 MB/s），全部保存后再进行下一步。
   - **② 刷入 U-Boot**：上传对应机型的 loader 镜像 → 输入确认词 `FLASH` → 开始刷写。
     - SG350H：按镜像头自动判断 kernel 槽 / env 引导模式。
     - G7615V1：只显示一个上传框（`uboot.bin`），走 env 模板模式。
     - 未适配机型（`generic`）此页明确提示未适配，只能备份。

> 页面内嵌在二进制里：**换新版工具后需要重启设备上的 `serve` 进程**页面才会更新。

### B. Windows 一键刷机助手

1. 把以下文件放同一目录：
   - `zx27913x-uboot2-helper.exe`（从发布 zip 解压）
   - `zx27913x-uboot-tools`
   - 对应机型的 loader（如 SG350H 的 `sg350h_loader_env.bin`、G7615V1 的 `g7615_loader.uImage`）
2. 填 IP / 端口 / 用户名 / 密码，点「一键刷入zx27913x-uboot2引导」：
   - 自动判断是否特权模式；非特权先读设备信息识别机型，再按机型固定特权密码 `su` 提权（SG350H：`aDm8H%MdA`）。
   - 弹出询问框：**是**=先备份全部 MTD 分区再刷入，**否**=直接刷入，**取消**=停止。
   - 流程：注入 1.5 KB `zx_recv` → 电脑出站 TCP 18089 推送 `zx27913x-uboot-tools` 与 loader（带 CRC32）→ 执行 `flash-uboot` → 成功自动重启。
3. 「一键备份分区」：备份全部 MTD 分区到 `backup\<设备profile>\`（如 `backup\sg350h\`，重复备份直接覆盖同名 `mtdN-分区名.bin` + `backup.txt`），每个分区打印 `MB/s` 与耗时。备份走 `/dev/mtdN` 字符设备读（2.5–3.0 MB/s；`/dev/mtdblockN` 只有 ~0.8 MB/s）。

## 刷入协议（概要）

| 机型 | 镜像 | 模式 | 写入位置 | 额外动作 |
|---|---|---|---|---|
| SG350H | ZTE slot 头 + FIT（≤2 MiB） | kernel 槽 | 物理 0x200000 起 2 MiB | BootImageNum（others 偏移 0x16）不为 0 则原地归零 |
| SG350H | legacy uImage（≤1 MiB） | env 引导 | others(mt7) 内 0x100000 → 物理 0x4300000 起 1 MiB | 改 mtd1 env（0x180000，512 KiB）`bootcmd` 为 `nand read 0x88000000 0x4300000 0x100000; bootm 0x88000000` |
| G7615V1 | legacy uImage（≤0xaa800） | env 模板 | others(mt2) 内 0x20000 → 物理 0x320000 起 1.9 MiB | u-boot(mt1) 内 env 块 0x280000（128 KiB）整块写 loader 内嵌模板（CRC32 0x314ba83b） |

G7615V1 细节（含原厂 Linux 的坑：mtdblock 写 EPERM → 走 mtdchar、mtdblock 读回缓存过期 → char 读回）：见 [docs/MODELS.md](docs/MODELS.md)。

## 命令行参考（Linux 工具）

```text
zx27913x-uboot-tools                              # 裸执行 = 自动识别 + serve（web 3333）
zx27913x-uboot-tools model                        # 机型识别：parameter tags 优先，其次 Linux 设备名
zx27913x-uboot-tools sysinfo                      # 识别结果、实测分区表（offset/size）
zx27913x-uboot-tools info    [--profile id]       # 分区/受保护区域状态（只读）
zx27913x-uboot-tools probe                        # mtd 字符/块节点与 flags（只读）
zx27913x-uboot-tools backup  --out <dir> [--only mtd0,mtd1,...]
zx27913x-uboot-tools hash    --profile id
zx27913x-uboot-tools env-dump / env-set --set KEY=VALUE --confirm ENV
zx27913x-uboot-tools serve   [--listen 0.0.0.0:3333] [--staging-dir /var/tmp/zx-stage]
zx27913x-uboot-tools flash-uboot --profile <id> --image <loader> --confirm FLASH
zx27913x-uboot-tools stream-out --port <p> --file <path>   # 设备端流式发送（Windows 助手备份用）
zx27913x-uboot-tools flash   --confirm FLASH --base <boot备份> [--stage2 ...]  # 旧流程（保留）
zx27913x-uboot-tools pack    --model <id> --stage2 <raw.bin> --out <packed.bin>
```

`--profile` 可选，不传时自动识别。可用 profile：`sg350h`、`g7615v1`、`skd848`、`skd849`、`generic`。

`flash-uboot` 按 profile 分派：`sg350h` 走 `uboot_target`/`env_boot` 字段（按镜像头自动判断模式）；`skd848`/`skd849` 走 `uboot_target`/`bootimagenum`（kernel 槽模式）；
`g7615v1` 走 `src/env_tmpl_install.rs` 独立表（env 模板模式）。

## 构建

```sh
# Linux aarch64 静态
cargo test --lib
cargo build --release --target aarch64-unknown-linux-musl

# Windows 助手（交叉编译，需本地 mingw 链接器）
PATH=/home/work/tools/mingw64/usr/bin:$PATH \
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=/home/work/tools/mingw64/usr/bin/x86_64-w64-mingw32-gcc-posix \
cargo build --release --target x86_64-pc-windows-gnu --manifest-path win-helper/Cargo.toml
```

发版门槛：`cargo test --lib` 全过 + Linux/Windows 双目标构建成功；zip 内含 `zx27913x-uboot2-helper.exe`、
`zx27913x-uboot-tools`、`使用说明.txt`（**不含任何机型 loader**）。

## 目录

```
src/main.rs              入口/子命令
src/web.rs               Web UI + 刷 U-Boot 流程（上传/校验/各机型模式/擦写读回）
src/detect.rs            机型识别（物理地址特征 + BootImageNum 内容 + mtd 签名）
src/profiles.rs          机型 profile 表（SG350H/G7615V1/SKD848/SKD849/GENERIC 识别与刷写字段）
src/env_tmpl_install.rs  env 模板模式独立机型表（G7615V1：loader 槽 + env 模板，含 809B 模板）
src/mtd.rs               通用 MTD 读写（/proc/mtd、/sys/class/mtd、/dev/mtdN、/dev/mtdblockN；mtdchar 回退）
src/ops.rs               备份/区域写入/校验
src/env.rs               环境变量读写
src/index.html           Web 页面
docs/                    当前文档（README/MODELS/ADDING-MODEL）
docs/history/            早期调研与布局取证（历史记录，部分结论过时）
profiles/*.json          早期布局取证记录（历史）
win-helper/              Windows 单文件 GUI 助手（Rust/Win32）
```

## 版本

- **v1.3.13**（2026-12-28）：新增 SKD849（SK-D849 / ZX279131）profile 与 Windows 助手机型条目（按设备名 `SKD849` 识别，kernel 槽模式同 SKD848）；补 docs 与单元测试。
- **v1.3.12**（2026-12-23）：修复 G7615 `readback mismatch`——写入走 `/dev/mtdN` 字符节点时读回也用字符节点（mtdblock 页缓存不感知 char 写入）；env 读回同理。
- **v1.3.10**（2026-12-23）：G7615 `/dev/mtdblockN` 写 EPERM 时自动改用 `/dev/mtdN` 字符节点写；分区写入仍被拒时回退 `mtd0 whole` 绝对地址；打开/擦除/写入错误带上下文。
- **v1.3.9**（2026-12-23）：`Mtd::open` 错误带路径/分区/flags；mtdblock O_RDWR 被拒时回退 mtdchar；只读分区回退 mtd0 whole。
- **v1.3.8**（2026-12-23）：备份回传改走 `/dev/mtdN` 字符设备（G7615 从 0.8 MB/s → 2.5–3.0 MB/s）。
- **v1.3.7**（2026-12-23）：`stream-out` 1 MiB 块 + 4 MiB socket 缓冲/TCP_NODELAY；备份日志输出每分区 MB/s 与总平均速率。
- **v1.3.6**（2026-12-23）：Web 页同步支持 G7615V1（单个 loader 上传框，env 模板模式）。
- **v1.3.5**（2026-12-23）：`flash-uboot` 新增 G7615V1 env 模板模式（独立机型表）；Windows 助手 g7615v1 可直接刷入。
- **v1.3.4**（2026-12-23）：发布包不再打包任何机型 loader（通用工具，loader 按机型自行获取）。
- **v1.3.3**（2026-12-23）：Windows 助手备份目录改为 `backup\<设备profile>\`（无时间戳，重复备份覆盖）。
- **v1.3.2**（2026-12-23）：修复“先备份后刷入”误删 `/tmp/zxtools`、`/tmp/zx_recv` 导致卡住（`keep_tmp`）。
- **v1.3.1**（2026-12-23）：Windows 助手改为 `MODELS` 独立机型表；新增 `docs/ADDING-MODEL.md`；SG350H profile 契约测试。
- **v1.3.0**（2026-12-23）：Windows 助手新增「一键备份分区」按钮与刷入前询问框；Linux 工具新增 `stream-out`。
- **v1.2.0–v1.2.2**（2026-12-23）：Windows 单文件 Telnet 助手初版 / 非特权 `su` 提权 / 登录误判修复。
- **v1.1.0**（2026-12-23）：SG350H 双引导模式自动识别刷入（kernel 槽 / env 引导）。
- **v1.0.0**（2026-12-19）：SG350H 原厂固件实测通过；物理地址识别；BootImageNum 归零；启动不门控。

> v1.3.11 构建失败已撤回，未发布有效资产。

## 许可

GPL-2.0-only。
