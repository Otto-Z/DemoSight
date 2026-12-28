# 批次 2：全场击杀按段导出为多个 MP4 文件（分支 `feat/export-kill-segments`）

- 日期：2026-12-28
- 版本号：保持 `0.1.0` 不变
- 结论：完成 [NIGHT.md](NIGHT.md) 中 N12 剩余的第 2–4 步，保留原有「全场 N 次击杀（合并成一个视频）」不变，新增「全场 N 次击杀（每段一个文件）」：复用单个 `ClipSession` 后台顺序导出各分段，防覆盖命名（`-2.mp4`/`-3.mp4`），中途取消保留已导出片段且不留残片。

## 1. 改动内容

1. **`crates/demosight-platform/src/dialogs.rs`**
   - 新增 `choose_save_folder(title, sample_name)`：复用 `GetSaveFileNameW`（关闭 `OFN_OVERWRITEPROMPT`，预填首段文件名），返回父目录 `PathBuf`，零新依赖。
2. **`crates/demosight-app/src/review/library.rs`**
   - `Picked` 新增 `VideoFolder(PathBuf)`，分派到 `start_clip_batch`。
3. **`crates/demosight-app/src/clip_export.rs`**
   - 新增 `ClipBatchProgress`、`ClipBatchSummary`（含 `total_seconds` / `total_bytes`）、`ClipBatchExportJob` 与 `run_batch_export`。
   - 导出前确保输出目录存在；整个批次只初始化一次 `ClipSession`，依次导出各分段；中途取消立即中止当前段（不留残片），保留前序已完成的 `.mp4`。
4. **`crates/demosight-app/src/review/export.rs`**
   - 新增 `SegmentOrder`、`segment_file_name`（如 `01-R03-1kill.mp4`、`03-R12-2kills.mp4`）、`unique_output_path`（冲突时递增 `-2.mp4`/`-3.mp4`）、`kill_segment_orders`。
   - 新增 `Content::MatchKillFiles { player }`，放在 `MatchKills` 下方。
   - `Order` / `Running` / `Outcome` 兼容单文件与多文件；进度页显示 `"第 X 段，共 Y 段"` 与当前文件名，完成/取消页分别显示 `"已存好 N 个视频"` / `"已取消，保留 N 个视频"`。
   - 新增 2 个单元测试：`segment_file_names_include_index_round_and_kill_count`、`unique_output_path_never_overwrites_existing_files`。
5. **`crates/demosight-app/examples/clip_batch_check.rs`**
   - 新增无窗口批量导出验证示例（隔离数据目录在输出目录旁 `data/` 下，不触碰真实 `%LOCALAPPDATA%\DemoSight`）。

## 2. 验证证据

### 2.1 定向检查
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1 -Package demosight-app`：
  - 格式通过（1 秒），clippy `-D warnings` 通过（8 秒），测试通过（22 秒）
  - **300 通过，0 失败，0 忽略**（含新增 2 项单测与内置字体字形覆盖测试）。

### 2.2 真实录像批量导出与取消验证（`demo21.dem`）
- `cargo run --release --locked -p demosight-app --example clip_batch_check -- <samples>\demo21.dem .demosight-local\night\b2-batch-clips`：
  - 选中全场击杀最少选手（index 7，11 击杀，8 分段）
  - `run1 done in 30.3s: 8 files, 61.0s total, 83883679 bytes`（全部通过 MP4 `ftyp` 校验）：
    - `01-R01-1kill.mp4`（7,822,861 字节，7.00s）
    - `02-R09-1kill.mp4`（8,484,019 字节，7.00s）
    - `03-R10-2kills.mp4`（13,447,436 字节，8.57s）
    - `04-R13-1kill.mp4`（10,081,457 字节，7.00s）
    - `05-R13-1kill.mp4`（6,911,315 字节，7.00s）
    - `06-R17-2kills.mp4`（12,146,244 字节，9.30s）
    - `07-R19-2kills.mp4`（11,427,833 字节，8.12s）
    - `08-R21-1kill.mp4`（13,562,514 字节，7.00s）
  - 同目录重导第 1 段：`run2 overwrite-safe OK: 01-R01-1kill-2.mp4`（未覆盖原文件）
  - 第 2 段中途取消：`cancel OK: kept 01-R01-1kill.mp4 (7822861 bytes), segment 2 exists=false`

### 2.3 界面离屏截图（`scripts\shots.ps1 -Name b2-export -Only 12,13,14`）
- `12-export.png`（346 FPS，最慢 1% 3.9ms）：已打开核验，新增选项「全场 20 次击杀（每段一个文件）」与副标题「共 18 段，每次击杀前 5 秒到后 2 秒，分别存成独立文件」排版整齐，无重叠、无截断。
- `14-exported.png`（823 FPS，最慢 1% 1.9ms）：既有单段导出结果页正常（`20 秒，1080p，41.0 MB`）。

### 2.4 全量检查
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1`（隔离数据目录）：
  - 格式：通过，1 秒
  - clippy `-D warnings`：通过，6 秒
  - 测试：通过，332 秒
  - 测试数量：**831 通过，0 失败，13 忽略**（较批次 1 +2，即新增命名与防覆盖单测）
  - 真实数据文件夹：未变化。

## 3. 未验证说明
- 系统保存对话框 `GetSaveFileNameW`（无覆盖提示模式）未在真实窗口里用鼠标点击验证；导出逻辑本身已由无窗口 `clip_batch_check` 完整覆盖。
