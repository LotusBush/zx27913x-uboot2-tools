# zx27913x-uboot-tools (zx-uboot2-tools)

ZTE ZX279131/132/133 一键备份 + 刷 U-Boot 工具（profile 驱动，单文件静态二进制，无外部依赖）。
单文件静态 aarch64（musl）可执行程序，只依赖 libc 与通用 MTD 接口，可在 4.1 ~ 4.19 等不同 Linux 内核上直接运行。

## 运行

设备上直接执行（无参数）→ 自动识别机型 → 启动 web 界面 `http://<设备IP>:3333/`，默认在「① 备份」页。

```sh
./zx27913x-uboot-tools                 # 自动识别 + web (0.0.0.0:3333)
./zx27913x-uboot-tools serve --profile sg350h
```

流程：**① 备份（默认页） → 下一步 → ② 刷入 U-Boot（按机型动态显示）**。

## 刷 U-Boot（按机型决定写入位置）

Profile 里用 `uboot_target` / `bootimagenum` 定义每台机器：

| 字段 | 含义 | sg350h |
|---|---|---|
| `uboot_target.label` | 展示编号 | `mt3` |
| `uboot_target.partition` | /proc/mtd 分区名（原厂布局） | `kernel0` |
| `uboot_target.offset` / `max_bytes` | 分区内写入起点/最大长度 | `0` / `0x200000`（2 MiB） |
| `bootimagenum.label` | 展示编号 | `mt7` |
| `bootimagenum.partition` | 标记所在分区 | `others` |
| `bootimagenum.offset` | `BootImageNum=` 的偏移 | `0x16` |
| `bootimagenum.required` | 写 U-Boot 前必须等于的值 | `0` |

### SG350H 刷写页（两个上传口）

1. **① mt7（others）镜像** — 复写 `BootImageNum=0`：
   - 接受整分区镜像（6 MiB，如 `mtd7.bin`）或 ≤ 一个擦除块（128 KiB）的状态镜像；
   - 校验镜像内 `BootImageNum=0x00000000` 后才写入；整分区写满，小镜像只写首个擦除块（保留 others 内 ZXICVID 等其它块）。
2. **② U-Boot 镜像** — 写入 **mt3（kernel0）前 2 MiB**：
   - 校验 ZTE slot 格式：`0x99999999 44444444 55555555 aaaaaaaa` 头 + FIT `d00dfeed` @0x1e0，大小 ≤ 2 MiB（`sg350h_loader_slot.bin`）；
   - **写入前必读设备当前 `BootImageNum`，必须为 `0`** 才允许写 U-Boot；不是 0 直接拒写并提示先上传 mt7 镜像；
   - 按 128 KiB 擦除块擦除→写入（0xFF 补齐 2 MiB）→逐块读回校验。

页面顶部显示当前 `BootImageNum` 实测值；模型不同、`flash_form` 不同，第二步显示的上传项与写入目标自动不同（其他机型配自己的 `partition/offset/label` 即可）。

## 其他机型 / 旧流程

`g7615v1`（3 MiB boot，zte3m：stage2 + 槽位 + 厂商区保留）、`skd848`（standard）仍走 boot 分区 stage2 合成/校验流程；profile 未配置 `uboot_target` 时保持原行为。

## 安全门禁

1. **只读优先**：`info` / `check` / `env-dump` / `backup` 不写一个字节。
2. **机型自动识别**：/proc/mtd 分区签名 + stage1 指纹，无唯一匹配不猜。
3. **写入范围校验**：目标分区必须存在且 `offset+max_bytes ≤ 分区大小`。
4. **镜像格式校验**：U-Boot 必须是 ZTE slot + FIT；mt7 镜像必须 BootImageNum=0。
5. **BootImageNum 门禁**：写 U-Boot 前实时读取，必须为 0。
6. **逐擦除块擦写 + 读回校验**，坏块即止。

## 构建

```sh
cargo build --release --target aarch64-unknown-linux-musl   # 静态、strip
```

## Profiles

`profiles/sg350h.json`、`profiles/g7615v1.json`、`profiles/skd848.json` 为只读取证记录；代码内 `src/profiles.rs` 为运行时源（两处同步维护）。

许可：GPL-2.0-only。
