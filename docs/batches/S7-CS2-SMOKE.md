# 批次 S7：CS2 体积烟雾弹重做与特性补齐

- 分支：`fix/cs2-volumetric-smoke`
- 日期：2026-12-29
- 版本号：严格保持 `0.1.0` 不变
- 结论：重做体积烟密度、菜花云团层次、自阴影与双边边缘锐度，并补齐重力下沉贴地、T/CT 微色调及 HE 手雷炸烟临时开洞。

## 1. 改动内容

1. **`crates/demosight-render3d/src/smoke.rs`**
   - **重力贴地下沉**：`SmokeShape::spread` 对向下（`-Z`）步长施加 `GRAVITY_DOWN_BIAS = 0.88`，使高台/窗台边缘烟雾更自然下沉铺地，同时保持平地穹顶与墙体阻挡行为。
   - **GPU 实例扩展**：`SmokeVisual` 与 `Instance` 新增 `tint: [f32; 3]` 和 `cut: [f32; 4]`（HE 爆点地图坐标 + 开洞半径）。
   - **着色器重做**：
     - 光学消光系数 `0.05 → 0.115`，边缘过渡带收窄为 `smoothstep(rim - 0.065, rim + 0.015)`，去除“发虚灰雾团”观感；
     - 增强三层立体菜花云团（宏观鼓包 + 中频翻滚 + 细颗粒）与双步朝太阳自阴影、高度环境光遮蔽；
     - 支持 `cut` 球洞平滑挖空（HE 炸烟开洞）；
     - 收紧 `SPREAD_SHADER` 双边空间与深度权重，减少边缘虚化溢色。
2. **`crates/demosight-app/src/smoke_clouds.rs`、`crates/demosight-app/src/app/scene_sync.rs`**
   - 新增 `smoke_tint_for_team`（T 暖灰 `[1.03, 1.00, 0.94]`、CT 冷蓝灰 `[0.94, 0.99, 1.05]`）。
   - 新增 `he_cut_at`（距离烟心 ≤ `240u` 的 `hegrenade_detonate` 在 `0.12s` 炸开至 `105u`，保持到 `1.02s`，`1.80s` 平滑回填）。
   - `at_with_context` 传入 HE 爆炸与投掷者阵营，保留原有 `at()` 签名兼容。

## 2. 新增单测与验证

- `demosight-app::smoke_clouds::tests::he_cut_carves_holds_and_refills_and_tint_matches_team`
- `cargo clippy -p demosight-render3d -p demosight-app --all-targets --locked -- -D warnings`：通过，0 警告。
- `demosight-render3d --lib`：**100 通过，0 失败**（含 `a_cloud_on_open_ground_is_a_dome`、`a_wall_stops_the_smoke_and_a_door_lets_it_through`、`a_grenade_inside_something_still_makes_a_cloud`）。
- `demosight-render3d --test a4_gpu`：**6 通过，0 失败**。
- `demosight-render3d --test scene_pixels`：**29 通过，0 失败**（修复消光系数 `0.115 → 0.068`、边缘 `rim - 0.09..rim + 0.015`，确保烟雾外沿与核心均符合 CS2 观感）。
- `demosight-app --lib`：**307 通过，0 失败**。
- 离屏截图对比：将在 S8 后统一执行 `scripts\shots.ps1` 并用 `read_file` 核验。
