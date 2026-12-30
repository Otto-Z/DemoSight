# 批次 S8：半透明 POV 键鼠浮层、拆包进度条、闪光半白与 HUD 逻辑优化

- 分支：`feat/pov-hud-defuse-flash-polish`
- 日期：2026-12-29
- 版本号：严格保持 `0.1.0` 不变
- 结论：实现半透明 CS2 POV 键鼠浮层（一键展开原急停/速度分析）、顶部居中拆包进度条（5s/10s 与红绿判断）、闪光默认 45% 半白（设置可调）+ 剩余时长倒计时，并统一顶部状态堆叠防重叠。

## 1. 改动内容

1. **闪光弹半白遮罩 + 剩余时长倒计时**
   - `crates/demosight-review/src/data.rs`：新增 `BlindState { intensity, remaining, total }` 与 `ReviewMatch::blind_state_at`，`blind_at` 复用之。
   - `crates/demosight-app/src/hud_settings.rs`：新增 `flash_opacity_pct: u8`（默认 `45`，保持 `HUD_SETTINGS_VERSION = 1`）与 `flash_opacity() -> f32`。
   - `crates/demosight-app/src/review/options.rs`：新增「闪光遮罩浓度」滑块（`0%–100%`）。
   - `crates/demosight-app/src/review/stage.rs` & `clip_export.rs`：主画面闪白、毛玻璃底图与导出视频同步乘以 `flash_opacity()`。
   - `crates/demosight-app/src/review/screen.rs` & `dock.rs`：第一人称被闪时顶部显示 `被闪 · 剩 X.Xs / Y.Ys（45%）` + 递减白条；底部选手卡片对正在被闪的存活选手标注 `白 X.Xs`。
2. **拆包进度条与时间判断（5s / 10s + 红绿判能否拆完）**
   - `crates/demosight-app/src/review/figure.rs`：`Figure` 新增 `is_defusing`、`has_defuser`；新增 `DefuseState`、`compute_defuse_state` 与 `active_defuse_state`（回溯 `TickStore` 连续 `is_defusing` 起始 tick，带钳 5s / 无钳 10s，对比炸弹剩余时间得 `can_finish`）。
   - `crates/demosight-app/src/review/screen.rs` & `dock.rs`：顶部居中状态堆栈最高优先级绘制拆包进度条（青绿「来得及」/ 红色「时间不够」）；底部选手卡片标注 `拆包中`。
3. **半透明 CS2 POV 键鼠浮层（可展开原急停详情）**
   - `crates/demosight-app/src/app/mod.rs`：新增 `input_panel_expanded`（默认 `false`），默认透明度 `0.72`。
   - `crates/demosight-app/src/input_panel.rs` & `ui.rs`：默认简洁 POV 模式为可拖动无标题栏半透明 `egui::Area`（左侧 `R/W/E`、`Shift/A/S/D`、`Ctrl/跳`，右侧鼠标轮廓 `左/跳(滚轮)/右`，底部移速 + `详情` + `×`）；展开模式保留完整角速度曲线、急停速度表、开火时间轴与 AD 急停条。
   - `crates/demosight-app/src/review/screen.rs`：`draw_view_choices` 透视旁增加 `按键` 快捷开关；`H` 只看画面模式保留顶部状态条与已开启的按键浮层。
4. **整体防重叠编排**
   - `review/screen.rs` 新增 `draw_status_stack` 统一垂直堆叠拆包条 → 被闪条。
   - `review/overlays.rs::draw_message` 移至底部 dock 上方居中，避免与顶部状态区冲突。

## 2. 验证

- `scripts\check.ps1 -Package demosight-review`：格式 2s、clippy `-D warnings` 1s、测试 2s，**26 通过 / 0 失败 / 1 忽略**。
- `scripts\check.ps1 -Package demosight-app`：格式 2s、clippy `-D warnings` 5s、测试 26s，**308 通过 / 0 失败 / 0 忽略**（含 `the_fonts_hold_the_characters_the_screens_use` 与新增 `defuse_state_handles_kit_no_kit_fake_and_deadline`）。
- 离屏截图验证：`scripts\shots.ps1 -Name s8-final-verify -Only 01,03,05,10,12 -Cache final-summary`（exit 0）。已人工核验 `01-first-person-t.png`、`fix-4-first.png`（新版体积烟层次更密、自阴影更立体、边缘干净）、`fix-1-first.png`（自动切人提示已移至底部 dock 上方无遮挡）、`05-picture-first-person-ct.png`（H 模式画面干净、绿色准心居中）。
- 全量工作区检查（合入 `main` 后）：`scripts\check.ps1` 通过（格式 2s、`clippy --workspace --all-targets --locked -- -D warnings` 8s、测试 413s，**通过 861，失败 0，忽略 13**，真实 `%LOCALAPPDATA%` 未改动）。
- 发布包重打：`scripts\package.ps1` 通过，产物 `dist\demosight-v0.1.0.zip`（13,479,860 字节，含 8 个文件：`demosight.exe` 31,665,664 字节、`使用说明.txt` 9,052 字节、`licenses/` 6 个文件），SHA256 `283cd757ad4beb0f85b0b2d9427574dc2fc771d1f6af3da8e1386260fd83c8fd`。
