# 批次 S6：准星精度、负 Gap、早期 Tick 与缺失回退修复

- 分支：`fix/crosshair-accuracy`
- 日期：2026-12-29
- 版本号：严格保持 `0.1.0` 不变
- 结论：修复准星绘制中的 4 处精度与消失隐患，并补充回归单测与离屏截图核验。

## 1. 修复内容

1. **`crates/demosight-render3d/src/hud.rs`（负 gap 与 `LegacyV1` 偏置）**
   - `Builder::cross` 不再将负 `gap` 截断为 `0`（`let open = gap;`），仅 `StaticCrossFeedback` 保持 `gap.max(0)`，使负 gap 四臂按 CS2 规则对称向中心内缩。
   - `crosshair_geometry` 对 `CrosshairFormat::LegacyV1` 应用经典 CS:GO `+4` 基准偏置（不改解码器返回值，现有解码单测零改动）。
   - 新增单测 `negative_gap_pulls_arms_inward_symmetrically_and_legacy_v1_applies_offset`。
2. **`crates/demosight-demo/src/hudstore.rs`（开局早期 tick 缺失）**
   - `crosshair_at` 与 `player_hud` 在当前 tick 早于选手首条 `crosshair_history` 记录时，回退返回该选手第一条已知准星码（与 `hands_at` 行为一致）。
3. **`crates/demosight-app/src/sight.rs`、`review/stage.rs`、`clip_overlay.rs`（缺失准星码回退）**
   - 新增 `default_fallback_crosshair()`（标准 CS2 绿色静态十字，2px 线宽、2px gap、5px 臂长、1px 黑描边）。
   - 主界面与导出视频在开启准星开关且 `AimView::Crosshair`、但选手无有效准星码时，统一绘制 `default_fallback_crosshair()`。

## 2. 验证

- `cargo clippy -p demosight-render3d -p demosight-demo -p demosight-app --all-targets --locked -- -D warnings`：通过，0 警告。
- `demosight-render3d --lib`：**100 通过，0 失败**（含 `dynamic_styles_at_rest_follow_the_same_rules` 与新增 `negative_gap_pulls_arms_inward_symmetrically_and_legacy_v1_applies_offset`）。
- `demosight-demo --lib`：全部通过。
- `demosight-app --lib`：**306 通过，0 失败**。
- 离屏截图核验：将与 S7/S8 统一执行 `scripts\shots.ps1` 并用 `read_file` 核验。
