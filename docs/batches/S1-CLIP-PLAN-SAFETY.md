# S1：修复 `ClipPlan::new` 极端时长整数溢出

- 分支：`fix/clip-plan-overflow-guard`
- 版本：`v0.1.0`
- 修改文件：`crates/demosight-clip/src/plan.rs`、`docs/batches/S1-CLIP-PLAN-SAFETY.md`

## 问题原因

`ClipPlan::new` 原先在遍历完所有片段后才检查 `seconds > MAX_CLIP_SECONDS`。若前面某段传入极大的有限 `end_tick`（例如 `1e20` 或 `f64::MAX`），`(seconds * f64::from(fps)).round() as usize` 会饱和为 `usize::MAX`，随后下一段执行 `previous + 1` 在 debug 构建下发生整数溢出 panic。

## 修改内容

在 `crates/demosight-clip/src/plan.rs` 的 `ClipPlan::new` 中：

1. 将单段时长非有限检查与累计时长上限检查移入片段循环内：若 `!segment_seconds.is_finite()`、`!seconds.is_finite()` 或 `seconds > MAX_CLIP_SECONDS`，立即返回 `Err(ClipError::InvalidPlan(...))`，并移除循环后的重复检查。
2. 将 `first_frames` 显式标注为 `vec![0usize]`，并将 `previous + 1` 改为 `previous.saturating_add(1)` 作为额外保护。
3. 新增单元测试 `extreme_durations_return_err_without_overflow_panic`，覆盖：
   - 多段 `end_tick = 1e20`
   - 单段 `end_tick = f64::MAX`
   - 多段 `end_tick = f64::MAX`
   - 合法极小速度（`MIN_SPEED = 0.1`）使总时长超过 `MAX_CLIP_SECONDS`

## 验收结果

在隔离 `LOCALAPPDATA`（`.demosight-local\worker-data`）下执行：

- `cargo fmt --all --check`：通过（exit 0）
- `cargo clippy -p demosight-clip --all-targets -- -D warnings`：通过（exit 0，无警告）
- `cargo test -p demosight-clip`：通过（`25 passed; 0 failed; 0 ignored`，doc-tests `0 passed; 0 failed; 0 ignored`）
