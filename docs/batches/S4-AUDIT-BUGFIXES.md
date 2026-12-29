# 批次 S4：全代码只读巡检与 P0/P1 Bug 批量修复

- 分支：`fix/audit-p0-p1-fixes`
- 日期：2026-12-29
- 版本号：严格保持 `0.1.0` 不变
- 结论：修复 3 组低并发只读巡检确认的 **14 处** P0/P1 真实问题（含导出线程跳过交互初始化），并补充回归单测；全工作区 `scripts\check.ps1` **856 通过 / 0 失败 / 13 忽略**，`clippy -D warnings` 0 警告，真实数据文件夹未变。

## 1. 修复清单

| 编号 | 级别 | 位置 | 问题与修复 |
|---|---|---|---|
| 1 | P0 | `crates/demosight-app/src/audio_scene.rs` (`build_footsteps`) | `column.vel[row]` 在 `derive_velocity()` 清空 `vel` 后走回退音效路径会越界 panic；改用 `store.velocity_at(&column.id, tick).unwrap_or([0.0; 3])` 与 `hypot`。 |
| 2 | P1 | `crates/demosight-app/src/ui.rs`、`ab_loop.rs` | A-B 循环开启「回到 A 前停 1 秒」时，`ui.rs` 误传 `manual_pause = true` 且 `ab_loop.rs` 在 `!playing` 时取消等待，导致永远无法自动恢复；移除误传并仅在 `manual_pause` 时取消等待。 |
| 3 | P1 | `crates/demosight-app/src/app/practice.rs` (`reset_global_hotkeys`) | 替换 `GlobalHotkeyService` 时新旧 HWND 并发抢占热键导致默认绑定冲突失效；赋值前先 `set_enabled(false)`。 |
| 4 | P1 | `crates/demosight-app/src/app/practice.rs` (`execute_window_commands`) | `WindowPlacement` 为物理像素，直接传入 `egui::ViewportCommand::OuterPosition/InnerSize` 会在 HiDPI 下二次缩放偏移；新增 `physical_placement_to_points` 按 `pixels_per_point` 换算并防御非有限值。 |
| 5 | P1 | `crates/demosight-app/src/clip_export.rs` (`PictureReader::read`) | `recv_timeout(Duration::ZERO)` 将 `Disconnected` 当作 `Timeout` 导致 GPU 丢失时死循环；改为明确返回 `Err(failed("GPU 映射回调断开"))`。 |
| 6 | P1 | `crates/demosight-app/src/app/mod.rs` (`for_export` / `new_inner`) | `for_export` 先调 `Self::new` 再置 `is_export: true`，导致无窗口导出线程也注册全局热键、扫描候选录像；抽成 `new_inner(cc, is_export)` 跳过无关交互初始化。 |
| 7 | P1 | `crates/demosight-platform/Cargo.toml`、`src/steam.rs` | `reg.exe` 输出经 UTF-8 解码会损坏中文 Steam 路径；启用 `Win32_System_Registry` 并改用 Win32 `RegGetValueW`（UTF-16，64/32 位视图）只读查询。 |
| 8 | P1 | `crates/demosight-demo/src/events.rs`、`crates/demosight-review/src/data.rs` | 同 tick 多个 `Damage` 事件按 `(actor, target, ...)` 排序导致交叉火力伤害统计错乱；在 `stable_sort` 中按 `Reverse(health_post)` 排序，`count_health_lost` 按 `(tick, Reverse(left))` 排序并钳制 `(before - left).min(hurt.hit)`。 |
| 9 | P1 | `crates/demosight-demo/src/lib.rs` (`events_in_range`) | `start > end` 且中间有事件时 `lo > hi` 触发切片越界 panic；抽成 `events_slice_in_range` 并使用 `lo..hi.max(lo)`。 |
| 10 | P1 | `crates/demosight-analysis/src/metrics/visibility.rs` | `unknown` 漏判 `&& !wall_blocked`，把墙体遮挡敌对 pair 误标为 `unknown` 且共用 `fallback_reported` 掩盖 `EYE_HEIGHT_FALLBACK`；补上 `!wall_blocked` 并拆分 `unknown_reported`。 |
| 11 | P1 | `crates/demosight-render3d/src/flames.rs` | 4x MSAA 火焰顶边像素外插使 `1.0 - y < 0`，`pow` 产生 NaN 绕过 `body < 0.004`；钳制 `y = clamp(in.at.y, 0.0, 1.0)`、`max(1.0 - y, 0.0)` 并改用 `if (!(body >= 0.004))`。 |
| 12 | P1 | `crates/demosight-audio/src/spatial.rs`、`mixer.rs` | 非有限 `base_gain` 或坐标导致 NaN 污染整条混音总线并静音所有声道；在 `spatialize`/`spatialize_curve` 返回零增益，在 `mixer::request` 直接拒绝非有限增益。 |
| 13 | P1 | `crates/demosight-assets/src/{resource.rs,map_cache.rs,animation.rs}` | 畸形缓存超大 `count` 导致预分配 OOM、`expected_level_bytes` 与 `u64::from(d)` 乘法溢出；新增 `checked_expected_level_bytes`、校验 `bytes <= remaining()`、`decode_clip` 在 track 预分配前校验 `offsets.len() >= frames`。 |
| 14 | P1 | `crates/demosight-render3d/src/frame_render.rs` (`upload_actors`) | 写入 `palette_buffer` 槽位 `0..MAX_ACTORS` 前未清空 `skinned_draws` / `outline_slots` / `dynamic_shadow_hashes[0]` / `dynamic_shadow_spots[0]`；补齐清理防止别名污染。 |

## 2. 新增回归单测

- `demosight-app::ab_loop::tests::pause_before_loop_resumes_when_clock_is_paused_without_manual_pause`
- `demosight-app::app::practice::tests::physical_placement_scales_by_dpi_and_guards_non_finite`
- `demosight-demo::events::tests::stable_sort_orders_same_tick_damage_by_health_post_descending`
- `demosight-demo::tests::events_in_range_with_inverted_bounds_returns_empty`
- `demosight-review::data::tests::same_tick_crossfire_preserves_causal_hp_decay`
- `demosight-audio::spatial::tests::non_finite_distance_returns_zero_gain`
- `demosight-audio::mixer::tests::non_finite_cue_gain_or_position_is_rejected_without_poisoning_mix`
- `demosight-assets::map_cache::tests::checked_level_bytes_and_reader_count_reject_overflow_and_overread`

## 3. 验证证据

- `cargo check -p demosight-platform --locked`：通过（`Win32_System_Registry` 兼容现有 `Cargo.lock`）。
- `cargo fmt --all` + `powershell -ExecutionPolicy Bypass -File scripts\check.ps1`：
  - 格式：通过，2 秒
  - clippy（`--workspace --all-targets --locked -- -D warnings`）：通过，10 秒
  - 测试：通过，390 秒
  - 测试数量：**通过 856，失败 0，忽略 13**（较 M9 的 848 新增 8 项回归单测）
  - 真实数据文件夹：未变化。
