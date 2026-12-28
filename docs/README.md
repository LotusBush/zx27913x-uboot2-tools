# 文档索引（当前实现）

| 文档 | 内容 |
|---|---|
| [../README.md](../README.md) | 项目总览、支持机型、快速开始、命令、版本 |
| [MODELS.md](MODELS.md) | **当前支持状态**：各机型识别、loader 文件、刷入模式与物理地址、G7615/RAM 细节与已实机验证记录 |
| [ADDING-MODEL.md](ADDING-MODEL.md) | 增加新机型 SOP（只追加独立机型表、不改旧机型条目/常量、回归门槛） |
| [history/](history/README.md) | 2026-12-08 早期调研与布局取证（**历史记录，部分结论已过时，不代表当前实现**） |

## 当前一句话状态（2026-12-28）

- **SG350H (ZX279133)**：已支持。按 loader 镜像头自动判断：ZTE slot → kernel 槽模式（写 0x200000 + BootImageNum 归零）；
  legacy uImage → env 引导模式（写 others 0x4300000 + 改 mtd1 env bootcmd）。
- **G7615V1 (ZX279132)**：已支持。legacy uImage loader 走 **env 模板模式**（others 0x320000 写 loader + u-boot 0x280000 写整块 env 模板），
  原厂 Linux 下 Web 与 Windows 助手刷入均已实机验证通过（2026-12-23）。
- **SKD848 (ZX279131)**：已支持（按设备名识别）；kernel 槽模式（写 kernel0 0x200000 前 2 MiB + BootImageNum 归零），2026-12-25 工具侧适配。
- **SKD849 (ZX279131)**：已支持（按设备名 `SK-D849` 识别）；kernel 槽模式同 SKD848，2026-12-28 工具侧适配（loader 待实机验证）。
- **generic**：兜底，仅备份。
- 备份：Web（浏览器下载 `/dev/mtdN` 字符设备）与 Windows 助手（`stream-out`，同样走 `/dev/mtdN`，实测 2.5–3.0 MB/s）。
