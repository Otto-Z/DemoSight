# 批次 S5：枪械掉落声音核查与修复

- 分支：`fix/audio-weapon-drop`
- 日期：2026-12-29
- 版本号：严格保持 `0.1.0` 不变
- 结论：通过只读检查本地 CS2 `soundevents/game_sounds_physics.vsndevts_c` 与 `demo21.dem`（31,547 条音效事件），定位并修复枪械掉落声异常的 3 个根因。

## 1. 实证诊断发现

1. **缺失的距离衰减曲线（导致全图炸响）**
   - `weapon.Rifle.Impact`（637 次）、`weapon.Pistol.Impact`（448 次）、`weapon.Sniper.Impact`（75 次）、`weapon.C4.Impact`（107 次）、`weapon.Flashbang.Impact`（94 次）、`defuser.Impact`（219 次）在 KV3 中都定义了 `distance_volume_mapping_curve`（例如 `41u → 1.0, 257u → 0.31, 1200u → 0.0`），但**省略了 `use_distance_volume_mapping_curve` 布尔键**。
   - 原 `game_sounds.rs` 使用 `on("use_distance_volume_mapping_curve")`（缺省当作 `false`），把这些曲线全部丢弃，导致掉枪声回退到 `SoundGroup::Items` 的 **4096u** 衰减距离。
2. **忽略 `impact_speed_input_volume_mapping_curve`（音量放大 3–10 倍）**
   - 176 条物理音效中有 116 条启用了碰撞速度音量映射曲线。例如 `weapon.Rifle.Impact` 的 `volume = 1.50`（`0 → 0.114`, `203 → 0.305`, `408 → 1.0`），`weapon.Sniper.Impact` 的 `volume = 2.00`（`0 → 0.099`, `242 → 0.371`, `394 → 1.0`）。原代码直接按 `1.5–2.0` 满额播放。
3. **短间隔连续物理弹跳防抖不足**
   - `demo21.dem` 中 `weapon.Rifle.Impact` 有 488/637 次、`weapon.Sniper.Impact` 有 58/75 次间距 ≤ 16 tick（常见 4 tick），叠加子事件（`weapon.bass.impact` / `weapon.Sniper.Impact.Metal`）后形成刺耳连响。

## 2. 修复内容

- **`crates/demosight-assets/src/game_sounds.rs`**
  - 当 `distance_volume_mapping_curve` 存在且 `use_distance_volume_mapping_curve` 未显式设为 `false` 时，默认保留该曲线（立即恢复 `weapon.*.impact` 1200u 与 `defuser.Impact` 406u 的真实 CS2 距离衰减）。
  - 新增 `SoundEventDef::speed_curve` 解析 `use_impact_speed_input_volume_mapping_curve` 与 `impact_speed_input_volume_mapping_curve`。
- **`crates/demosight-assets/src/sound.rs`**
  - `GameSound` 新增 `speed_curve` 字段并在 `load_game_sounds` 中透传。
- **`crates/demosight-app/src/audio_scene.rs`**
  - 对携带 `speed_curve` 的物理碰撞音效按中轻掉落参考速度（`100 u/s`）线性插值缩放 `base_gain`（例如 `weapon.Rifle.Impact` 降至约 `0.31`，与 CS2 实际掉枪听感一致），并对 `physics` 组施加 `0.9` 增益上限。
  - `build_recorded` 中对 `physics` 组最小防抖时间设为 `0.20s`。

## 3. 新增单测与验证

- `demosight-assets::game_sounds::tests::physics_impact_keeps_distance_curve_when_toggle_is_omitted_and_parses_speed_curve`
- `demosight-app::audio_scene::tests::physics_impact_gain_scales_by_speed_curve`
- 经 `scripts\check.ps1 -Package demosight-assets` 与 `-Package demosight-app` 验证全部通过（`clippy -D warnings` 0 警告）。
