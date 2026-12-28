# M1：倒地尸体穿墙改善

- 分支：`fix/fallen-wall-clipping`
- 范围：
  - `crates/demosight-app/src/fallen.rs`
  - `crates/demosight-app/examples/fallen_audit.rs`（新增只读审计示例）
  - `docs/batches/M1-FALLEN-CLIPPING.md`（本记录）
- 版本保持：`0.1.0`

## 问题与改动

在 9 场样例录像（覆盖 `de_mirage`、`de_dust2`、`de_anubis`、`de_inferno`、`de_nuke` 共 5 张地图、1,403 具倒地尸体）上，用只读示例 `fallen_audit` 对倒地稳定后（`fall.seconds = 2.0`）的 11 个关键骨骼（`pelvis`、`spine_3`、`head_0`、`arm_lower_L/R`、`hand_L/R`、`leg_lower_L/R`、`ankle_L/R`）从选手原点沿水平射线（起始高度 `max(bone_z, 20.0)`，忽略法线水平分量 `< 0.3` 的地面/缓坡）检测是否命中墙面。

基线数据显示：15.4%（216/1,403）的尸体存在关键骨骼穿墙，其中 89.3%（350/392）的骨骼穿墙发生在未被 `body_parts` 纳入的上肢骨骼（`arm_lower_L/R`、`hand_L/R`）。

对 `crates/demosight-app/src/fallen.rs` 的改动：

1. **加密候选旋转角 `TURNS`**：从原先稀疏的 11 个角度（`0, ±25, ±50, ±80, ±120, ±160`）加密为每 15° 一档共 24 个角度（`0, ±15, ±30, ..., ±165, 180`），按旋转绝对值从小到大排序，确保开阔处仍优先保持原动作朝向。
2. **静止位选型纳入上肢骨骼**：保留 `body_parts`（7 个核心骨骼）供跌落过程 `aside` 和支撑面拟合使用（避免伸出的手臂误导坡度拟合或导致跌落中身体大幅偏移），新增 `full_body_parts`（核心 7 骨骼 + `arm_lower_L/R` + `hand_L/R`），在 `rest_on_map` 中优先尝试 11 骨骼全部避墙，空间不足时依次退回 7 核心骨骼 → 4 端点骨骼 → `flat`。
3. **增加避墙迭代并增加稳定姿态二次检查**：`Ground::room` 迭代上限从 5 次提高至 8 次，改善墙角/窄道多墙面收敛；新增 `settle_clear`，在确定 `height`、`lean` 与掉落高度 `drops` 后的实际 3D 稳定姿态上（按 `origin.z - drops`）复核关键骨骼避墙，并限制附加平移上限 `MAX_SETTLE_NUDGE = 32.0` 防止远距离瞬移。
4. **补充单元测试**：新增 3 个单测，覆盖上肢避侧墙、15° 候选角排序与两墙墙角避墙、斜墙减小偏移。

## 审计数据对比（修改前 vs 修改后）

审计命令（隔离缓存至 `.demosight-local/m1-cache`，禁用录像缓存，不写入真实用户目录，不输出玩家昵称或 SteamID）：

```powershell
cargo run --release -p demosight-app --example fallen_audit
```

### 汇总对比（9 场录像，5 张地图，1,403 具尸体）

| 指标 | 修改前 | 修改后 | 变化 |
|---|---:|---:|---:|
| 存在穿墙的尸体数（任意关键骨骼） | 216 / 1,403 (15.4%) | 7 / 1,403 (0.5%) | -96.8% |
| 核心骨骼穿墙尸体数 | 6 / 1,403 (0.4%) | 5 / 1,403 (0.4%) | -1 具 |
| 上肢骨骼穿墙尸体数 | 216 / 1,403 (15.4%) | 7 / 1,403 (0.5%) | -96.8% |
| 骨骼穿墙总次数 | 392 | 58 | -85.2% |
| 核心骨骼穿墙次数 | 42 | 35 | -16.7% |
| 上肢骨骼穿墙次数 | 350 | 23 | -93.4% |
| 最大骨盆相对原点偏移 `max_shift` | 64.1u | 64.1u | 不变 |
| 最深穿墙（含掉落边缘） | 85.66u (`arm_lower_L`) | 85.80u (`arm_lower_L`) | 边缘高差掉落用例 |

### 分骨骼穿墙次数

| 骨骼 | 修改前 | 修改后 |
|---|---:|---:|
| `pelvis` | 6 | 5 |
| `spine_3` | 6 | 5 |
| `head_0` | 6 | 5 |
| `arm_lower_L` | 126 | 6 |
| `arm_lower_R` | 41 | 6 |
| `hand_L` | 145 | 5 |
| `hand_R` | 38 | 6 |
| `leg_lower_L` | 6 | 5 |
| `leg_lower_R` | 6 | 5 |
| `ankle_L` | 6 | 5 |
| `ankle_R` | 6 | 5 |

### 分录像对比

| 录像 | 地图 | 尸体数 | 修改前穿墙尸体 | 修改后穿墙尸体 | 修改前骨骼穿墙 | 修改后骨骼穿墙 |
|---|---|---:|---:|---:|---:|---:|
| `demo21.dem` | `de_mirage` | 173 | 23 (13.3%) | 0 (0.0%) | 37 | 0 |
| `demo09.dem` | `de_dust2` | 178 | 20 (11.2%) | 2 (1.1%) | 40 | 12 |
| `demo11.dem` | `de_mirage` | 162 | 33 (20.4%) | 2 (1.2%) | 75 | 22 |
| `demo12.dem` | `de_anubis` | 119 | 12 (10.1%) | 0 (0.0%) | 18 | 0 |
| `demo13.dem` | `de_inferno` | 144 | 25 (17.4%) | 1 (0.7%) | 49 | 11 |
| `demo15.dem` | `de_anubis` | 145 | 24 (16.6%) | 0 (0.0%) | 38 | 0 |
| `demo17.dem` | `de_dust2` | 189 | 32 (16.9%) | 0 (0.0%) | 49 | 0 |
| `demo18.dem` | `de_anubis` | 179 | 27 (15.1%) | 2 (1.1%) | 52 | 13 |
| `vitality-vs-red-canids-m1-nuke.dem` | `de_nuke` | 114 | 20 (17.5%) | 0 (0.0%) | 34 | 0 |

## 剩余 7 具穿墙尸体说明

用 `--details` 复查剩余 7 具（不输出玩家信息）：

- **6 具高差掉落用例**（`drop` 在 `37.3u`–`72.9u`）：选手在阳台/箱子/高台边缘阵亡，按骨盆下方探测高度垂直掉落后，原点距离立面墙仅 `0.7u`–`29.3u`，需要超过 `MAX_SETTLE_NUDGE = 32.0` 的大幅平移才能避开墙体，为避免瞬移保留在原处。其中 5 具导致全部 11 骨骼穿墙，1 具仅右臂穿墙（`de_anubis` `tick=136656`，`drop=37.3`）。
- **1 具平地边沿用例**（`de_dust2` `tick=40564`，`drop=0.0`）：仅 `arm_lower_L` 穿墙 `4.9u`（命中面法线 `nz=0.22`）。

这些高差掉落用例涉及边缘悬空/掉落物理策略调整，未在本批次盲目放宽位移上限，建议后续单独评估。

## 验收命令与结果

- `cargo fmt --all --check`：通过（exit 0）
- `cargo clippy -p demosight-app --all-targets -- -D warnings`：通过（exit 0）
- `cargo test -p demosight-app fallen`：通过（10 passed; 0 failed; 0 ignored; 282 filtered out）
- `cargo run --release -p demosight-app --example fallen_audit`：通过（exit 0；`7/1403 (0.5%)`，较基线 `216/1403 (15.4%)` 下降 96.8%）

未验证项：未做真实窗口截图目检（纯逻辑与射线审计验证；后续合并后可在统一截图验证时复查）。
