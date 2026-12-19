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

### SG350H 刷写页（只需上传 U-Boot 镜像）

**mt7（others）没有加密**：6 MiB 分区里只有 132 字节非 0xFF（开头 120 字节明文
`UpModeInfo=...,BootImageNum=0x00000000,DownloadState=...` 文本 + 0x580000 处的 `ZXICVID`），
所以不需要上传 mt7 镜像：

1. **U-Boot 镜像** — 写入 **mt3（kernel0）前 2 MiB**：
   - 校验 ZTE slot 格式：`0x99999999 44444444 55555555 aaaaaaaa` 头 + FIT `d00dfeed` @0x1e0，大小 ≤ 2 MiB（`sg350h_loader_slot.bin`）；
   - **写入前实时读取 `BootImageNum`**（others 偏移 0x16 的 `BootImageNum=0xXXXXXXXX`）：
     - 已为 `0` → 直接写；
     - 不为 `0` → 自动**原地改写**为 `0x00000000`（仅替换这 8 位十六进制数字，读首擦除块→改值→擦写回→复读校验），
       others 的其它内容（ZXICVID 等）原样保留；改写失败或仍不为 0 则拒绝写 U-Boot；
   - 按 128 KiB 擦除块擦除→写入（0xFF 补齐 2 MiB）→逐块读回校验。

页面顶部显示当前 `BootImageNum` 实测值；模型不同、`flash_form` 不同，第二步显示的上传项与写入目标自动不同（其他机型配自己的 `partition/offset/label` 即可）。
（兼容保留：若服务端收到手工 staged 的 `mt7.bin` 仍会先按整分区/状态头校验写入。）

## 机型识别：按保留分区的物理地址+大小（sg350h 统一一个 profile）

不再用「分区数量 / 全表顺序 / 分区名」认机型。SG350H 只看三个固件布局共有的**保留分区
物理地址+大小**（`/sys/class/mtd/mtdN/offset` + `size`）：

| 保留分区 | 物理地址 | 大小 |
|---|---|---|
| boot | 0x00000000 | 2 MiB |
| kernel1 | 0x02200000 | 32 MiB |
| others（mt7，`BootImageNum=` 文本特征） | 0x04200000 | 6 MiB |
| parameter tags | 0x04800000 | 4 MiB |
| GN25L95_datas | 0x0ff00000 | 1 MiB |

五项地址+大小全对、且 `others` 开头确有 ASCII `BootImageNum=` 即判定为 `sg350h`。
这样**原厂 15 分区、ZWRT 官方 7 分区、自编译 ZWRT 9 分区**都命中同一 profile，不分别写死签名。

写入目标也按物理地址定位（不看分区名/序号）：U-Boot 写物理 **0x200000** 起 2 MiB
（原厂分区叫 kernel0，自编 ZWRT 叫 loader，ZWRT 官方叫 ubiconcat0）；BootImageNum 在
物理 0x4200000 的 others（mt7）偏移 0x16。权限仍由内核准：只读分区（flags 无 MTD_WRITEABLE）
直接返回明确的「只读分区」错误。

## 其他机型 / 旧流程

`g7615v1`（3 MiB boot，zte3m：stage2 + 槽位 + 厂商区保留）、`skd848`（standard）仍走 boot 分区 stage2 合成/校验流程；profile 未配置 `uboot_target` 时保持原行为。

## 启动不设门禁（通用 Linux 工具）

- `./zx27913x-uboot-tools`（裸启动 = `serve`）**不做启动门控**：自动识别失败的机型回落 `generic`
  profile 照常打开 Web 页面，默认在备份页，**备份/查看分区可用**。
- 机型未适配的门禁只放在「刷入 U-Boot」步骤：点「下一步」进入第二步时页面直接显示
  「当前机型尚未适配：无法在此刷写 U-Boot。备份功能可正常使用」，不提供上传口，
  `POST /api/flash` 也会拒写。适配新机型只需补一个 profile（`uboot_target` / `bootimagenum`）。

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
