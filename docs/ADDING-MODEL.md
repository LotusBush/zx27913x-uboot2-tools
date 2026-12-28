# 增加新机型 SOP（隔离与回归规则）

目标：**加新设备只做“新增”，不改旧设备逻辑**。旧设备（SG350H / G7615V1 / SKD848 / generic）已实机验证过，
后续不会再退回逐台重测，所以任何重构都不得改变它们的常量、分支与产物。

## 铁律

1. **一个机型 = 一份独立数据表**，共享代码只按表驱动，不得在公共流程里写 `if model == "xxx"`。
2. 加新机型 = 追加一条数据；旧条目一个字节都不改（除非用户明确要求改该机型）。
3. 新功能若只服务新机型：在表结构里加可选字段（`Option<...>` / `&[]`），旧机型填 `None` / 空；
   不要改旧机型的已有字段值。
4. 不得删除/重排已有 profile 的 `phys_features`、`mtd_signature`、`uboot_target`、`env_boot`、
   `bootimagenum`、常量偏移；地址/大小写错会直接把旧机型的刷写打偏。
5. 每次改动后必须跑回归（见 §4）并确认旧机型的单元测试仍通过。

## Linux 工具（zx27913x-uboot-tools）

- 机型数据只在 `src/profiles.rs`：
  - 新增 `pub const XXX: Profile = Profile { ... };`（放在 GENERIC 之前）
  - 在 `profiles::all()` 末尾追加 `("xxx", &XXX)`
  - 必须提供 `phys_features`（保留分区物理地址+大小）或 `mtd_signature`，以及 `bootimagenum` 内容特征；
    识别逻辑（`detect.rs`）完全按这些表字段匹配 + 唯一性消歧，不加机型名 if。
- 刷入行为由 profile 字段驱动：
  - kernel 槽：`uboot_target` + `bootimagenum`
  - env 引导：`env_boot`（loader 落点/大小、env 分区/偏移/大小、bootcmd 文本）
  - 其他特殊流程必须新建独立的可选字段或独立模块，并在公共入口按 `Option` 分派；禁止改已有字段语义。
- 命令/Web 共用同一组校验函数（`validate_slot_image` / `validate_legacy_uimage` /
  `apply_env_bootcmd` / `do_flash_kernel_write`），新机型只填表，不复制粘贴改判断。

## Windows 助手（win-helper）

- 机型表 `MODELS: &[WinModel]`（`src/main.rs`）：
  ```rust
  WinModel {
      profile: "新机型id",          // 必须与 Linux 工具 profiles::all() 的 id 一致
      title: "机型名 (SoC)",
      priv_pass: "固定特权密码",     // 无则 ""
      loader_files: &["xxx_loader.bin", ...], // 同目录候选文件名，按优先级
      detect: detect_xxx,           // 独立 fn，只用 /proc/mtd 结果/探测输出做判定
  }
  ```
- 加机型 = 在 `MODELS` 末尾追加一项 + 新增一个 `detect_xxx` 函数；不改已有项、不改公共流程；
  loader 由 `loader_files` 数据驱动，特权提权由 `priv_pass` 驱动。
- `detect_xxx` 必须只依据设备返回特征（分区名+大小、model 字符串），不能靠“非 A 即 B”的兜底。
- 新机型若需新刷入方式：在 `src/` 加**独立可选表/模块**（如 `env_tmpl_install.rs`），命令行走 CLI 分支查表；
  **Web 页（`flash_form_html`/`flash_hint`/`do_flash`）必须同步改**，不能只改 CLI 而页面仍是旧表单。
  新机型要登记 `MODELS` 的 `loader_files`（第 1 个是推荐文件名），并在发布说明写明 loader 获取方式。
- 公共流程（登录→探测→提权→注入 zx_recv→上传→flash-uboot/备份）不允许出现 `match profile`。

## 4. 回归门槛（每次发版前）

```bash
# Linux 工具：单元测试（含各机型识别/profile 契约/镜像校验/env CRC）
cargo test --lib

# Linux 静态构建
cargo build --release --target aarch64-unknown-linux-musl

# Windows 助手交叉编译（需要本地 mingw 链接器）
PATH=/home/work/tools/mingw64/usr/bin:$PATH \
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=/home/work/tools/mingw64/usr/bin/x86_64-w64-mingw32-gcc-posix \
cargo build --release --target x86_64-pc-windows-gnu --manifest-path win-helper/Cargo.toml
```

发布包（`zx27913x-uboot2-win-helper.zip`）是通用工具包，只含：`zx27913x-uboot2-helper.exe`、
`zx27913x-uboot-tools`、`使用说明.txt`。**不得打包任何机型的 loader 固件**（loader 随各机型自己的
发布页/仓库分发，用户按机型下载后放进程序同目录；工具按 `loader_files` 自动选取）。

手工回归（只读、不改设备）：在某台旧机型上运行 `zx27913x-uboot-tools sysinfo`，确认仍识别为旧机型、
分区表/保留特征命中与上一版一致；Windows 助手启动后对旧机型仍显示正确 profile 且 loader 候选未变。

## 5. 当前模型表（append-only）

| profile | 识别特征 | kernel 槽 | env 引导 | 特权密码 |
|---|---|---|---|---|
| `sg350h` | 保留分区物理地址+大小（boot@0 2M、kernel1@0x2200000 32M、others@0x4200000 6M、parameter tags@0x4800000 4M、GN25L95@0xff00000 1M） | `uboot_target` 0x200000/2M + BootImageNum 归零 | `env_boot` others 0x4300000 1M + mtd1 0x180000 env bootcmd | `aDm8H%MdA` |
| `g7615v1` | mtd 签名（u-boot 3M / others 2M / kernel1 48M / dbus 2M…） | 无 | env 模板模式：`src/env_tmpl_install.rs` 独立表（legacy uImage → others 0x320000/1.9M + u-boot 0x280000 env 128K 整块模板） | （未登记；原厂 Telnet 以 root 登录） |
| `skd848` | 保留分区物理地址+大小（boot@0 2M、kernel1@0x2200000 32M、others@0x4200000 6M、parameter tags@0x4800000 4M、awifi@0xfc00000 4M） | `uboot_target` 0x200000/2M + BootImageNum 归零 | 无（env 模式不可行） | `aDm8H%MdA` |
| `skd849` | 设备名 `SK-D849`（parameter tags TAGH0201 tag 2183；失败再读 Linux model）；保留分区物理地址+大小同 SKD848 | `uboot_target` 0x200000/2M + BootImageNum 归零 + `SKD849 loader` 门控 | 无 | `aDm8H%MdA` |
| `generic` | 兜底（仅备份） | - | - | - |
