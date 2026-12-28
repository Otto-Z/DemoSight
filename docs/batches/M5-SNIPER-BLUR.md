# M5：狙击镜开镜移动模糊与多分辨率回归测试

分支：`feat/sniper-move-blur`（基线：`a5c9aaf`）

## 改动摘要

1. **纯几何与模糊模型（`crates/demosight-render3d/src/scope.rs`）**
   - 新增 `SNIPER_BLUR_DEADZONE_SPEED = 34.0`（急停死区）、`SNIPER_BLUR_FULL_SPEED = 150.0`、`SNIPER_BLUR_THRESHOLD = 0.01`。
   - 新增 `sniper_blur_for_speed(speed_xy: f32) -> f32`：速度 `<= 34.0` u/s 或非有限值时返回 `0.0`；`34.0..150.0` u/s 使用 smoothstep 平滑过渡到 `1.0`；高于 `150.0` 钳位到 `1.0`。
   - `SniperScope` 新增 `pub blur: f32`（钳位至 `0.0..=1.0`，`for_picture` 默认 `0.0` 保持向后兼容），新增 `for_picture_with_blur(center, height, blur)`、`core_reticle_alpha()` 与 `blur_layers(width, height)`。
   - `blur <= 0.01` 时不产生任何模糊层，核心十字线保持 `alpha = 255`、2px（1080p）锐利绘制；移动时按 3 档由宽到窄叠加半透明黑带并轻微柔化核心透明度。
   - `ScopedSight` 新增 `overlay_with_blur(center, height, blur)`，`overlay` 转发 `0.0`。

2. **共用绘制层（`crates/demosight-app/src/sight.rs`）**
   - 新增 `sniper_blur(enabled, speed_xy)` 与 `paint_sight_with_blur(painter, picture, aim, sight, blur)`，`paint_sight` 转发 `0.0`。
   - 主界面与导出视频共用同一套模糊计算与十字线绘制逻辑。

3. **设置持久化与开关（`crates/demosight-app/src/hud_settings.rs`、`crates/demosight-app/src/review/options.rs`）**
   - `HudSettings` 新增 `pub sniper_move_blur: bool`（`#[serde(default = "default_true")]`，默认 `true`），保留旧 JSON 兼容及高版本拒写保护。
   - 设置页 `overlay_options` 新增开关：“开镜移动模糊” / “狙击镜随移动速度柔和虚化”。

4. **主界面与导出接线**
   - `crates/demosight-app/src/review/figure.rs`：`Figure` 新增 `pub speed_xy: f32`，从 `TickStore::velocity_at(id, tick)` 计算水平速度 `v[0].hypot(v[1])`。
   - `crates/demosight-app/src/review/stage.rs`：`draw_crosshairs` 使用 `sight::sniper_blur` 与 `sight::paint_sight_with_blur`。
   - `crates/demosight-app/src/clip_overlay.rs`：`ClipOverlay` 新增 `pub player_speed_xy: f32` 与 `pub sniper_move_blur: bool`，通过同一 `sight::sniper_blur` + `sight::paint_sight_with_blur` 绘制。
   - `crates/demosight-app/src/clip_export.rs`（最小化修改，经父任务批准）：仅在 `OverlayFacts` / `collect` / `paint` 中从 `TickStore::velocity_at` 与 `player.hud_settings.sniper_move_blur` 透传上述字段。

## 验证结果

在隔离 `LOCALAPPDATA`（`.demosight-local\worker-data`）下执行并通过：

- `cargo fmt --all --check`：通过（0 差异）
- `cargo clippy -p demosight-render3d -p demosight-app --all-targets -- -D warnings`：通过（0 警告）
- `cargo test -p demosight-render3d scope`：8 passed; 0 failed; 0 ignored
- `cargo test -p demosight-app sight`：13 passed; 0 failed; 0 ignored
- `cargo test -p demosight-app hud_settings`：6 passed; 0 failed; 0 ignored
- `cargo test -p demosight-app clip_overlay`：4 passed; 0 failed; 0 ignored
- `cargo test -p demosight-app the_fonts_hold_the_characters_the_screens_use`：1 passed; 0 failed; 0 ignored

新增测试覆盖：
- `sniper_blur_for_speed` 死区（`0.0`、`30.0`、`34.0`、负值、`NaN`、`Inf`）、斜坡（`90.0`、`120.0`）与钳位（`150.0`、`250.0`）。
- `blur_layers` 静止与阈值（`0.01`）为空、移动（`0.5`/`1.0`）对称且由宽到窄透明度递增。
- 多分辨率几何与模糊缩放：`1080p`（`1920x1080`）、`1440p`（`2560x1440`）、`4:3`（`1440x1080`）、小画中画（`386x190`）。
- `sight.rs`：`blur=0` 仅 2 条纯黑 2px 核心条；`blur=0.75` 输出 6 条半透明模糊层 + 2 条柔化核心条。
- `clip_overlay.rs`：开启模糊时输出 6+2 条，关闭开关时恢复 2 条纯黑锐利条，并与主界面调用路径输出矩形/颜色完全一致。
- `hud_settings.rs`：旧 JSON 缺少 `sniper_move_blur` 默认反序列化为 `true`，高版本拒写保护测试保持通过。

## 未验证项

- 未进行真实 CS2 `.dem` 开镜跑动的离屏/窗口实拍截图人工目检（本批次为纯逻辑与单元回归验证，无 GPU 渲染管线改动）。
- 未运行全工作区 `cargo test --workspace`。
