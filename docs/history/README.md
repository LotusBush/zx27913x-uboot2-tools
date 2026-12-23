# 历史调研记录（已归档，仅供参考）

本目录下的文档是 2026-12-08 前后在 **尚未完成刷入实现** 时写的早期调研/取证记录：

- `stage1-findings.md`、`UBOOT-BRIEF.md`、`ZX-FLASHING-ECOSYSTEM.md`、`ZX-UBOOT-FEASIBILITY.md`、
  `REFERENCES.md`、`FAMILIES.md`：当时的可行性判断与生态分析，**其中若干"做不到"的结论后来被实机推翻**
  （例如"G7615 写入不行"——现已在原厂 Linux 下通过 `env 模板 + others 0x320000` 成功刷入）。
- `SG350H-LAYOUT.md`、`G7615V1-LAYOUT.md`、`SKD848-LAYOUT.md`：分区/内部布局的原始取证记录，
  事实数据仍可参考，但其中"处置/计划"列写的是当年设想，**不代表当前实现**。

当前真实行为、支持状态、刷写位置与已实机验证的结果，一律以：

- 仓库根 [README.md](../../README.md)
- [docs/README.md](../README.md)
- [docs/MODELS.md](../MODELS.md)
- [docs/ADDING-MODEL.md](../ADDING-MODEL.md)

为准。
