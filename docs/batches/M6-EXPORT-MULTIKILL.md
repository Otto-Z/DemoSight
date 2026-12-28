# 批次 M6：全场多杀按段导出（分支 `feat/export-multikill-segments`）

- 日期：2026-12-28
- 版本号：保持 `0.1.0` 不变
- 结论：在视频导出菜单中复用 B2 的 `ClipBatchExportJob` 与 `kill_segment_orders`，新增「全场多杀（N 段，每段一个文件）」快捷选项；仅在选手至少有 1 段 `kill_count >= 2` 时显示，底部摘要总长与多杀子集严格一致，编号从 `01` 连续重排。

## 1. 改动内容

1. **`crates/demosight-app/src/review/export.rs`**
   - 新增枚举变体 `Content::MatchMultiKillFiles { player: usize }`。
   - 新增纯函数 `pub fn filter_multikill_orders(orders: Vec<SegmentOrder>) -> Vec<SegmentOrder>`：仅保留 `kill_count >= 2` 的分段，并用 `segment_file_name(new_index + 1, order.round_number, order.kill_count)` 从 `01` 起顺序重编号文件名。
   - 在 `clip_offers` 中仅当 `filter_multikill_orders(...)` 非空时追加 `Content::MatchMultiKillFiles { player }`（0 段多杀时不显示，保持导出菜单简洁）。
   - 标题：`"{player} 全场多杀（{n} 段，每段一个文件）"`。
   - 副标题：`"仅含 2 杀及以上，每次击杀前 5 秒到后 2 秒，分别存成独立文件"`。
   - `Offer::plan` 由筛选后的多杀分段重新构建，确保底部摘要 `"共 {n} 段，总长 {len}"` 与多杀子集一致；保存对话框默认文件名自动复用 `prepare_clip` 取首段多杀 `file_name` 的既有逻辑。
   - 新增 2 个单元测试：
     - `filter_multikill_orders_keeps_2k_plus_and_renumbers_from_01`
     - `filter_multikill_orders_returns_empty_when_only_1k`
2. **`crates/demosight-app/examples/clip_batch_check.rs`**
   - 保留原有 B2 全部校验（全段导出、`-2.mp4` 防覆盖、第 2 段中途取消无残片）。
   - 新增全员 `filter_multikill_orders` 断言（验证仅保留 `kill_count >= 2` 且从 `01` 连续重编号），并选取多杀段数最少的选手将多杀子集导出至 `<out_dir>\multikill`，逐一校验非空及 MP4 `ftyp` 头。

## 2. 验证证据

### 2.1 格式、Clippy 与单元测试（隔离 `LOCALAPPDATA` 至 `.demosight-local\worker-data`）
- `cargo fmt --all --check`：通过（exit 0）。
- `cargo clippy -p demosight-app --all-targets -- -D warnings`：通过（exit 0）。
- `cargo test -p demosight-app export`：**10 通过，0 失败，0 忽略**（291 filtered out，0.01s），含新增 2 项多杀过滤单测。
- `cargo test -p demosight-app the_fonts_hold_the_characters_the_screens_use`：**1 通过，0 失败，0 忽略**（300 filtered out，0.09s），新增中文字符全部被内置字体覆盖。

### 2.2 真实录像批量与多杀导出验证（`demo21.dem`）
- `cargo run --release -p demosight-app --example clip_batch_check -- <samples>\demo21.dem .demosight-local\m6-batch-clips`（隔离 `LOCALAPPDATA` 至 `.demosight-local\worker-data`）：
  - 原有 B2 校验：
    - `selected player index 7 (11 kills, 8 segments)`
    - `run1 done in 40.6s: 8 files, 61.0s total, 83869024 bytes`：
      - `OK 01-R01-1kill.mp4  7809725 bytes  7.00s`
      - `OK 02-R09-1kill.mp4  8477434 bytes  7.00s`
      - `OK 03-R10-2kills.mp4  13417747 bytes  8.57s`
      - `OK 04-R13-1kill.mp4  10089710 bytes  7.00s`
      - `OK 05-R13-1kill.mp4  6903363 bytes  7.00s`
      - `OK 06-R17-2kills.mp4  12167958 bytes  9.30s`
      - `OK 07-R19-2kills.mp4  11442070 bytes  8.12s`
      - `OK 08-R21-1kill.mp4  13561017 bytes  7.00s`
    - `run2 overwrite-safe OK: 01-R01-1kill-2.mp4`
    - `cancel OK: kept 01-R01-1kill.mp4 (7809725 bytes), segment 2 exists=false`
  - 新增 M6 多杀校验：
    - `filter_multikill_orders verified across 10 players (114 1K segments dropped)`
    - `multikill export player index 1 (2 segments)`
    - `multikill done in 21.0s: 2 files, 26.3s total, 30600225 bytes`：
      - `OK 01-R01-3kills.mp4  22762585 bytes  18.40s`
      - `OK 02-R24-2kills.mp4  7837640 bytes  7.88s`

## 3. 未验证说明
- 本次任务未运行离屏截图脚本 `scripts\shots.ps1`，也未在真实窗口里用鼠标点击验证导出面板及系统保存对话框。
- 未运行全工作区 `scripts\check.ps1`（按本次分工仅执行 `fmt --all --check`、`demosight-app` clippy、定向单测与 `clip_batch_check`）。
