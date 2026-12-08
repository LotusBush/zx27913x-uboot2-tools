# zx-stock2ubi

ZTE ZX279131/132/133 的一键备份 + 刷写生态（profile 驱动，只读优先）。
Profile-driven flashing kit for ZTE ZX279131/132/133: read-only first, backup-gated writes.

## 机型 / Profiles

| id | 机型 | SoC | 引导分区 | stage2 | 槽区 | env |
| --- | --- | --- | --- | --- | --- | --- |
| `sg350h` | ZTE ZXHN SG350H | ZX279133 | `boot` 2 MiB | `0x020000`+704 KiB（U-Boot 2021.01） | `0x0E0000` 640 KiB 空闲 | 主 `0x180000` + 3 份备份 |
| `g7615v1` | ZTE ZXHN G7615V1 | ZX279132 | `u-boot` 3 MiB | `0x060000`+256 KiB（U-Boot 2016.01-rc3） | `0x1C0000` 768 KiB 空闲 | 单份 `0x280000` |

## 安全设计

1. **只读优先**：`info` / `check` / `env-dump` / `backup` 不写一个字节。
2. **指纹门禁**：stage1、厂商 blob、zboot ELF 区按 SHA-256 比对，不匹配即拒绝（`--allow-unknown` 才能放行），绝不"猜着写"。
3. **备份门禁**：任何写操作必须 `--manifest <file>`，且逐条校验备份文件 SHA-256；备份不完整直接拒绝。
4. **擦写白名单**：只允许 profile 里 `write=true` 的区域，且必须按 128 KiB 擦除块对齐；受保护分区永不擦。
5. **坏块即止**：目标擦除块是坏块就报错换槽，绝不硬写。
6. **逐块写后回读校验**：任何一块回读不一致立即报错。
7. `MTD_POWERUP_LOCK` / `MTD_NO_ERASE` 出现即拒绝。
8. 二次确认：写 env 需 `--confirm ENV`，刷写需 `--confirm FLASH`。

## 用法

```sh
zx-stock2ubi info   --profile sg350h
zx-stock2ubi check  --profile sg350h
zx-stock2ubi env-dump --profile sg350h
zx-stock2ubi backup --profile sg350h --out /mnt/usb1_1/zx-backup
zx-stock2ubi env-set --profile sg350h --set bootcmd=... --manifest /mnt/usb1_1/zx-backup/sg350h.sha256 --confirm ENV
zx-stock2ubi flash  --profile sg350h --stage2 stage2.bin --slot-a slotA.bin --slot-b slotB.bin \
                     --manifest /mnt/usb1_1/zx-backup/sg350h.sha256 --confirm FLASH
```

## 构建

```sh
cargo build --release --target aarch64-unknown-linux-musl   # 静态、strip，416 KiB
```

许可：GPL-2.0-only。参考实现：`pbs05/an758x-stock2ubi`（同一框架：预检 → 备份 → 写入 → 回读 → 可回滚）。
