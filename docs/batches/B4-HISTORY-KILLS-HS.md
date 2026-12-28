# 批次 4：跨场统计补齐「每回合击杀」与「爆头率」（分支 `feat/history-kills-hs`）

- 日期：2026-12-28
- 版本号：保持 `0.1.0` 不变（`RECORD_VERSION` 保持 `2` 不变，旧历史记录无需重读即可兼容）
- 结论：在 `demosight-history` 中新增 `Metric::KillsPerRound`（每回合击杀）与 `Metric::HeadshotRate`（爆头率），`Metric::ALL` 扩为 12 项；全部 10 场真实录像（8 场 FACEIT + 2 场 Nuke）不变量与重读核对通过，带真实数据的跨场统计截图清晰无重叠。

## 1. 改动内容

1. **`crates/demosight-history/src/stats.rs`**
   - 新增 `Metric::KillsPerRound`（标签 `每回合击杀`，`Unit::Each`，`more_is_better: Some(true)`）与 `Metric::HeadshotRate`（标签 `爆头率`，`Unit::Share`，`more_is_better: Some(true)`）。
   - `Metric::ALL` 扩为 12 项，严格按分子/分母跨场相加（复用 `Seat::kills()` 过滤 `by_opponent == true`；0 击杀时 `HeadshotRate.value()` 为 `None`）。
2. **`crates/demosight-app/src/review/history.rs`**
   - `number`：`KillsPerRound` 保留两位小数（如 `0.93`），`HeadshotRate` 按百分比整数显示（如 `42%`）。
   - `basis`：新增 `"{all} 回合共 {some} 杀"` 与 `"{all} 次击杀里有 {some} 次爆头"`。
3. **`crates/demosight-history/examples/history_report.rs`**
   - 顺手修复两处旧硬编码数组长度 `[Ratio::default(); 10]` → `vec![Ratio::default(); metrics.len()]`，并更新指标数量与说明文案。
4. **`crates/demosight-history/tests/stats.rs`**
   - 新增单测 `kills_per_round_and_headshot_rate_sum_counts_and_skip_team_kills`：验证跨场分子/分母相加、排除队友误杀、0 击杀返回 `None`、T+CT 及各地图相加等于总计。
5. **`docs/release/使用说明.txt`**
   - 更新说明：“跨场统计里暂时没有子弹命中率。”（保持 UTF-8 BOM `239,187,191` 与 `v0.1.0`）。

## 2. 验证证据

### 2.1 定向检查
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1 -Package demosight-history`：
  - 格式通过（1 秒），clippy `-D warnings` 通过（1 秒），测试通过（2 秒）
  - **20 通过，0 失败，1 忽略**（新增 1 项单测）。

### 2.2 10 场真实录像 `history_report` 核对（8 场 FACEIT + 2 场 Nuke）
- 统计范围：10 场，83 名选手，1,539 条死亡记录（1,530 条被对手击杀，9 条自杀/队友/炸弹）
- `1 逐场相加 = 总计（History 的 12 个指标）：对（83 人里不一致 0 人）`
- `2 作为 T + 作为 CT = 总计：对（不一致 0 处）`
- `3 各地图相加 = 总计：对（不一致 0 处）`
- `4 比率在 0–100 之间：对（检查了 574 个比率，最小 0.00%，最大 100.00%，超出 0 个；非比率指标为负或非有限 0 个）`
- `5 同一场读两遍总数不变：对（重读 10 场，内容一样 10 场，数值一样 10 场，问题 0 条，最后仍是 10 场）`

### 2.3 界面离屏截图
- 空状态：`scripts\shots.ps1 -Name b4-history -Only 15 -Cache b3-cleanup`（6,625 FPS，最慢 1% 0.5ms）。
- 有数据状态：将上述 10 场生成的 JSON 记录放入隔离目录后重拍 `.demosight-local\night\b4-history-pop\15-statistics.png`；已打开确认新增「每回合击杀」（例：`172 回合共 160 杀`，`0.93`）与「爆头率」（例：`160 次击杀里有 67 次爆头`，`42%`）两行及折线图显示清晰，无重叠、无截断。

### 2.4 全量检查
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1`（隔离数据目录）：
  - 格式：通过，1 秒
  - clippy `-D warnings`：通过，4 秒
  - 测试：通过，324 秒
  - 测试数量：**820 通过，0 失败，13 忽略**（较批次 3 +1，即新增 `kills_per_round_and_headshot_rate_sum_counts_and_skip_team_kills`）
  - 真实数据文件夹：未变化。
