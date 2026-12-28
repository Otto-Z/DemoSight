# M2：侧跑 / 斜向 / 后退步态时长同步与防滑步修复

分支：`fix/strafe-foot-slide`（基于 `a5c9aaff4f11318040ef5562ed3bfadd7382be6c`）
范围：仅修改 `crates/demosight-app/src/body_pose.rs`，新增本验收记录。

## 1. 问题分析

### 1.1 `Motion::step_on` 忽略移动方向
旧实现中 `Motion::step_on` 计算 `loop_seconds` 时始终只取前向基础片段（`{hold}_walk` / `{hold}_run` / `{hold}_crouch`）的时长：
- 当角色侧跑（`w`/`e`）、斜跑（`nw`/`sw`/`se`/`ne`）、后退（`s`）或蹲走侧移（`_crouch_w`/`_crouch_e`）时，`pose_of` 实际采样的是对应方向片段（通过 `steps_of` 查找，缺省回退 `clip_of`），而相位推进仍按前向片段时长运行。
- 若方向片段时长 `T_dir` 与前向片段时长 `T_fwd` 不同，该片段的实际播放倍率变为 `T_dir / T_fwd` 而非 `1.0×`，导致步频相对自身动画设计偏快或偏慢，加重侧跑、斜跑与后退时的滑步感。

### 1.2 `directions(velocity)` 与 `speed()` 的边界安全
- 零向量 `[0.0, 0.0]` / `[-0.0, -0.0]` 原先会走 `atan2(0.0, 0.0)` 返回 `("", "nw", 0.0)`；现直接返回 `("", "", 0.0)`。
- 非有限速度（`NaN`、`Inf`）原先在 `directions` 中会产生 `NaN` 权重；在 `speed()` 中 `f32::NAN.min(1.0)` 在 Rust 里会得到 `1.0`，可能污染 `pose_of` 中的混合权重 `Mix.sum`。现对非有限值统一安全返回 `0.0` / `("", "", 0.0)`。
- `360°/0°` 边界（如 `[100.0, -1e-20]`、`[100.0, -1e-4]`、`[100.0, 1e-4]`）通过 `rem_euclid(360.0)` 与 `% 8` 正确回绕到 `("", "nw", 0.0)` 或 `("ne", "", ≈1.0)`，无跳变。

### 1.3 `HURRY_SPEED` / `RUN_SPEED` / `WALK_SPEED` / `CROUCH_SPEED` 与方向步幅速度
- 现行常量（`WALK_SPEED = 136.0`、`RUN_SPEED = 225.0`、`CROUCH_SPEED = 96.0`、`HURRY_SPEED = 208.0`）保持不变。
- `hurry = (speed / fastest).clamp(1.0, 2.0)` 在低速至 `208.0`（站立）/`96.0`（蹲下）区间恒为 `1.0`，高速区间线性提升步频至 `2.0`。
- 本任务未读取 CS2 安装目录，**没有确认** Valve 各方向片段的真实步幅距离表，因此不做未经证实的方向速度常数猜测；本批次先彻底消除“方向片段时长 ≠ 前向片段时长”造成的相位速率误差，并在下方“未验证项”记录说明。

### 1.4 `pose_of` 方向边界与速度阈值连续性核查
- `Mix::add` 的忽略阈值为 `0.001`（最多 `0.1%` 的混合权重阶跃）。
- 方向混合权重 `1.0 - turned` 与 `turned` 在所有 `45°` 方向边界和 `0°/360°` 回绕处均连续（单测以 `0.25°` 步长遍历 `0°..=360°` 验证）。
- 速度权重 `moves = (speed / 136.0).min(1.0)`、`runs = ((speed - 136.0) / 89.0).clamp(0.0, 1.0)`、`creeps = (speed / 96.0).min(1.0)` 在 `WALK_SPEED`、`RUN_SPEED`、`CROUCH_SPEED` 阈值处均 `C⁰` 连续，单测以 `1 u/s` 步长遍历 `0..=300 u/s` 验证。

## 2. 改动设计

1. 提取私有共享函数 `step_clip(clips, hold, stance, direction)`，让 `Motion::loop_seconds` 与 `pose_of` 共用同一套方向片段查找与回退规则（`grenade -> knife`、`c4 -> pistol`，方向片段缺失时回退 `clip_of`）。
2. 新增 `Motion::loop_seconds(clips)`：
   - 取 `let (to, next, turned) = directions(self.velocity);`
   - 对 `_walk`、`_run`、`_crouch` 分别按 `1.0 - turned` 和 `turned` 线性混合两个相邻方向片段的时长（与 `pose_of` 完全一致的权重）。
   - 当 `turned <= 0.0`（含纯前向 `velocity[1] == 0, velocity[0] > 0` 与全部 8 个正/斜方向精确角度）时直接返回第一方向片段时长，跳过第二次查找，确保前向移动步率与旧实现逐位（bit-for-bit）一致。
   - 单个片段时长若非有限或 `<= 0.0`，回退到 `1.0`（与缺失片段一致），防止单个异常片段污染混合结果。
3. `Motion::speed()` 对非有限结果（含 `NaN`、`Inf` 及 `hypot` 溢出）返回 `0.0`。
4. `directions(velocity)` 对非有限输入与零向量安全返回 `("", "", 0.0)`。
5. `step_on` 内相位结果局部变量改为 `advanced`，避免遮蔽方向名 `next`。

## 3. 修改前后相位速率误差数值对比（合成单测片段）

说明：以下对比表基于 `body_pose::tests::directional_clips` 中的**合成测试片段时长**（非从 CS2 VPK 实测），用于精确量化方向片段时长不同时的相位推进误差（`err = (rate_old - rate_new) / rate_new`）。

| 场景（角度，方向键） | 前向基准 `T_fwd` (s) | 方向混合 `T_dir` (s) | 修改前速率 `loops/s` | 修改后速率 `loops/s` | 修改前误差 | 修改后误差 |
|---|---:|---:|---:|---:|---:|---:|
| 前向走（0°，`""`） | 1.0000 | 1.0000 | 1.0000 | 1.0000 | 0.00% | 0.00% |
| 前向跑（0°，`""`，225 u/s） | 0.7000 | 0.7000 | 1.5453 | 1.5453 | 0.00% | 0.00% |
| 纯左横移走（90°，`w`） | 1.0000 | 0.7500 | 1.0000 | 1.3333 | -25.00% | 0.00% |
| 纯右横移混合跑（270°，`e`，200 u/s） | 0.7843 | 0.6362 | 1.2751 | 1.5719 | -18.88% | 0.00% |
| 后退走（180°，`s`，120 u/s） | 1.0000 | 1.1500 | 1.0000 | 0.8696 | +15.00% | 0.00% |
| 后退跑（180°，`s`，225 u/s） | 0.7000 | 0.8400 | 1.5453 | 1.2878 | +20.00% | 0.00% |
| 斜向走（22.5°，`""`/`nw` 各 0.5） | 1.0000 | 0.9400 | 1.0000 | 1.0638 | -6.00% | 0.00% |
| 斜向走（67.5°，`nw`/`w` 各 0.5） | 1.0000 | 0.8150 | 1.0000 | 1.2270 | -18.50% | 0.00% |
| 蹲下左横移（90°，`w`，80 u/s） | 1.2000 | 0.9000 | 0.8333 | 1.1111 | -25.00% | 0.00% |
| 蹲下右横移（270°，`e`，80 u/s） | 1.2000 | 0.9600 | 0.8333 | 1.0417 | -20.00% | 0.00% |
| C4 左横移跑（90°，`w`→`pistol`，225 u/s） | 0.6800 | 0.5200 | 1.5908 | 2.0803 | -23.53% | 0.00% |

注：前向走/跑与所有纯前向工况已由单测 `forward_step_rate_matches_previous_behavior_exactly` 使用 `to_bits()` 验证与旧实现逐位一致。

## 4. 新增单元测试

在 `crates/demosight-app/src/body_pose.rs` 新增 4 个单元测试：
1. `forward_step_rate_matches_previous_behavior_exactly`：覆盖 8 组速度/蹲姿组合，断言与旧公式结果逐位一致。
2. `strafe_backward_and_crouch_strafe_use_directional_durations`：覆盖左/右横移、后退走/跑、蹲走左/右横移、方向片段缺失回退、C4 映射到 `pistol` 方向片段。
3. `diagonal_durations_and_poses_blend_smoothly_across_full_circle`：覆盖 `22.5°` / `67.5°` / `337.5°` 精确中点、以 `0.25°` 步长遍历 `0°..=360°` 验证时长与姿态连续性（`max_loop_step < 0.002`，`max_pose_step < 0.009`，解析最陡斜率 `1.4/180 ≈ 0.00778`），并验证 `0..=300 u/s` 速度阈值连续性。
4. `zero_slow_and_non_finite_velocities_and_durations_are_safe`：覆盖零/`-0.0`/极慢/`NaN`/`Inf` 速度、`360°/0°` 回绕边界、以及 `0.0`/`NaN` 异常方向片段时长回退保护。

## 5. 自检结果

隔离 `LOCALAPPDATA` 为工作区下的 `.demosight-local\worker-data` 后执行：

- `cargo fmt --all --check`：通过（exit 0）
- `cargo clippy -p demosight-app --all-targets -- -D warnings`：通过（exit 0，无警告）
- `cargo test -p demosight-app body_pose`：通过（exit 0；`demosight-app` lib 9 passed, 0 failed, 0 ignored, 284 filtered out；bins 各 0 tests）

## 6. 未验证项

- 未连接或读取 CS2 游戏目录，因此未在真实 Valve `.vnmclip_c` 时长表和真实录像渲染画面上目视核对侧跑滑步效果；后续可在用户本地离屏截图流程中对比实机观感。
- 未改动 `HURRY_SPEED` / `RUN_SPEED` / `WALK_SPEED` / `CROUCH_SPEED` 的方向化步幅速度缩放（需实测方向片段的真实步幅距离后再决定）。
