# M8a：拆分 `app.rs` 单体为内聚子模块

## 目标与范围

将 `crates/demosight-app/src/app.rs`（原 3,956 行）按职责拆分为 `crates/demosight-app/src/app/` 下的 6 个内聚子模块。

严格**零行为变更**纯重构：
- 不修改任何公开 API、结构体/枚举字段名、方法签名、逻辑或测试断言。
- `crates/demosight-app/src/lib.rs`、`views.rs` 及其他所有文件保持不动（`pub use camera_sync::first_person_input_from_state;` 与全部 `pub` 类型/函数在 `app/mod.rs` 原位导出）。
- 原先仅供 `app.rs` 内部使用的 7 个私有字段、5 个自由函数（`take_next_pending_upload`、`arms_model_id`、`camera_subject`、`last_seen`、`aim_camera`）与 1 个私有方法（`load_weapon_models`）改为 `pub(super)`，未扩大到 `pub(crate)` 或 `pub`。
- 原有 16 个单元测试原样迁移至 `app/tests.rs`（仅增加 `use super::camera_sync; use super::*;` 模块路径导入）。
- 注：`impl eframe::App for DemoSightApp` 原本位于 `crates/demosight-app/src/views.rs`，按范围约束未改动。

## 拆分前后行数对比

| 文件 | 行数 | 职责 |
|---|---|---|
| **拆分前** `crates/demosight-app/src/app.rs` | **3,956** | 单体文件（状态、加载、相机、场景同步、练习工具、窗口策略、测试） |
| **拆分后** `crates/demosight-app/src/app/mod.rs` | **1,030** | 模块声明与重导出、公开结构体/枚举、`DemoSightApp` 构造与基础方法（`new`/`for_export`/`open_arguments`/`refresh_candidates`/`record_frame_performance`/`performance_stats`/`sync_loading_mirrors`/音频与 HUD 缓存/诊断复制）、`model_id_for_team`/`team_color`/`project_players_fractional` |
| `crates/demosight-app/src/app/background.rs` | **912** | 后台加载：`open_demo`、`record_library_score_for_loaded_demo`、`start_library_scan`、`load_map`、`retry_last`、`poll_background`、`upload_one_pending_model`、`load_weapon_models` |
| `crates/demosight-app/src/app/scene_sync.rs` | **659** | GPU 地图上传与每帧场景组装：`upload_map_to_gpu`、`save_render_preferences`、`apply_render_settings_to_renderer`、`place_viewmodels`、`viewmodel_of`、`update_scene_actors` |
| `crates/demosight-app/src/app/practice.rs` | **486** | 练习辅助与窗口策略：全局热键、站位命令、A-B 循环、笔记/书签、全屏与副屏窗口模式、前后台性能策略 |
| `crates/demosight-app/src/app/camera_sync.rs` | **458** | 相机与回放控制：第一人称/跟随/自由视角辅助函数（`camera_subject`、`last_seen`、`place_follow_camera_behind`、`aim_camera`、`first_person_input_from_state`）、`set_camera_mode`、`sync_camera`、五视角切换（`rebuild_five_view_plan`/`swap_five_view_slot`/`switch_five_view_team`/`update_five_view`）、快捷键与跳转（`handle_shortcut_action`/`select_player`/`select_round`/`seek_event`/`jump_event` 等） |
| `crates/demosight-app/src/app/tests.rs` | **449** | 原有 6 个测试模块共 16 条单元测试（`a2_scene_tests`、`a2_action_tests`、`camera_tests`、`a5_model_animation_tests`、`t3_model_upload_tests`、`fullscreen_layout_tests`） |
| **拆分后合计** | **3,994** | +38 行（模块文档注释、`mod` 声明、`use super::*;` 与 `impl DemoSightApp` 包装） |

所有子模块均低于 1,100 行。

## 验收命令与结果

环境变量：`LOCALAPPDATA` 隔离至工作区 `.demosight-local\worker-data`（未触碰真实 `%LOCALAPPDATA%\DemoSight`）。

1. 格式检查：`cargo fmt --all --check`
   - 结果：通过（退出码 0；先对新拆分的 6 个文件执行 `rustfmt --edition 2024`，未修改范围外文件）。
2. Clippy 静态检查：`cargo clippy -p demosight-app --all-targets -- -D warnings`
   - 结果：通过（退出码 0，0 warnings，耗时 34.03s）。
3. 单元测试：`cargo test -p demosight-app`
   - 结果：通过（退出码 0）：
     - `lib`：`301 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`（1.41s），其中 `app::tests::*` 16/16 通过。
     - `bin audio_probe`：`0 passed; 0 failed; 0 ignored`
     - `bin demosight`：`0 passed; 0 failed; 0 ignored`
     - `bin demosight-clip`：`0 passed; 0 failed; 0 ignored`
     - `Doc-tests demosight_app`：`0 passed; 0 failed; 0 ignored`
