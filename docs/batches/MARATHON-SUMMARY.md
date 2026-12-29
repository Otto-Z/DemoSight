# DemoSight v0.1.0 连续攻坚总报告（B1–B6 / M0–M9 / S1–S3）

- 日期：2026-12-28
- 版本号：严格保持 **`0.1.0`** 不变
- 执行方式：主仓库 + 多波次并行子代理独立分支工作区（每批独立验证、截图/定量取证、文档记录后 `--no-ff` 合入 `main`）

## 1. 已完成批次总表

| 批次 | 分支 | 核心改动 | 关键量化证据 | 记录 |
|---|---|---|---|---|
| B1 | `fix/nuke-callouts-and-assists` | Nuke 6 个中文点位名 + 总结页过滤自身/同队/同阵营助攻 | `demo21` 与游戏内计分一致；Nuke 2 队友误伤助攻修正（5→4 差异） | `B1-NUKE-ASSISTS.md` |
| B2 | `feat/export-kill-segments` | 全场击杀分段多文件 MP4 导出（复用单 `ClipSession`） | `demo21` 8 段 61.0s / 83.9 MB（30.3s 完成），`-2.mp4` 防覆盖与取消保留通过 | `B2-EXPORT-KILL-SEGMENTS.md` |
| B3 | `refactor/remove-legacy-analysis` | 清理旧自动分析死模块并解除 `demosight-app` 依赖 | 移除 2,983 行死代码与 12 个死代码单测，画面零回归 | `B3-REMOVE-LEGACY-ANALYSIS.md` |
| B4 | `feat/history-kills-hs` | 跨场统计新增「每回合击杀」「爆头率」 | 10 场录像 83 人 5 项不变量 0 不一致，`RECORD_VERSION` 保持 2 | `B4-HISTORY-KILLS-HS.md` |
| B5 | `fix/depth-range-zero-one` | 投影深度切换至 wgpu 原生 `[0, 1]` + 视锥近平面修正 | `render3d` 131/0/2，`fix-*` 差 ≤ 0.015%（第一人称），FPS 波动 ≤ 3.8% | `B5-DEPTH-RANGE.md` |
| B6 | `chore/release-readiness` | 脱敏诊断摘要复制、打开日志目录、许可与 `heatel` 校验 | Windows 外部依赖 283/283 零缺失，`heatel` 4 补丁反向校验 exit 0 | `B6-RELEASE-READINESS.md` |
| M1 | `fix/fallen-wall-clipping` | 24 角度 + 上肢穿墙检测 + 8 次推离迭代 + `settle_clear` | 9 场 1,403 具尸体穿墙：**216 (15.4%) → 7 (0.5%)（-96.8%）** | `M1-FALLEN-CLIPPING.md` |
| M2 | `fix/strafe-foot-slide` | `Motion::step_on` 按方向剪辑时长混合 + 异常速度加固 | 前向 `to_bits()` 逐位不变，侧跑/后退/斜跑合成相位误差降至 0% | `M2-STRAFE-SLIDE.md` |
| M3 | `perf/mip-lut-and-render-hotpaths` | `OnceLock` sRGB↔linear LUT + `SunShadow::needs_update` + 复用 `effect_instances_scratch` | 2048² sRGB mip：**210.17 ms → 21.84 ms（9.62×）**，往返误差 0 | `M3-PERF-MIP-LUT.md` |
| M4 | `verify/all-maps-audit` | 新增 `maps_audit.rs` 体检全量官方地图与样本点位 | **16/16** 地图加载 0 错误、13/16 零警告、10/10 录像点位 0 缺失 | `M4-ALL-MAPS-AUDIT.md` |
| M5 | `feat/sniper-move-blur` | 大狙开镜移动模糊（主界面/导出共用，`开镜移动模糊` 开关） | `scope` 8 / `sight` 13 / `hud_settings` 6 / `clip_overlay` 4 全过 | `M5-SNIPER-BLUR.md` |
| M6 | `feat/export-multikill-segments` | 导出面板新增「全场多杀（2K+，每段一个文件）」快捷项 | 滤掉 114 个单杀段，成功导出 3K+2K，`12-export.png` 无重叠 | `M6-EXPORT-MULTIKILL.md` |
| M7 | `test/full-sample-soak-fuzz` | 10 场 `demo_check` + 600 跳 `soak` + 畸形输入抗崩单测 | 1,536,241 tick 0 非有限/0 回合异常；600 跳内存平直 `1,228.8 MB` | `M7-SOAK-AND-ROBUSTNESS.md` |
| M8a | `refactor/split-app-monolith` | `app.rs`（3,956 行）拆为 `app/` 6 个内聚子模块 | 零行为变更，全部文件 ≤ 1,030 行，`demosight-app` 301/0 | `M8A-SPLIT-APP.md` |
| M8b | `refactor/split-render3d-monolith` | `render3d/src/lib.rs`（4,683 行）拆为 7 个内聚子模块 | 零行为变更，全部文件 ≤ 1,105 行，`wave1-verify` vs `m9-final` 0 像素差 | `M8B-SPLIT-RENDER3D.md` |
| S1 | `fix/clip-plan-overflow-guard` | 修复 `ClipPlan::new` 极端 `end_tick` `previous + 1` 溢出 | 提前时长校验 + `saturating_add(1)`，`demosight-clip` 25/0 | `S1-CLIP-PLAN-SAFETY.md` |
| S2 | `feat/sniper-blur-visual-evidence` | 真实 `demo21` 大狙静止/移动模糊对比图取证 | 中心 240×240 差异 9,200 像素，总差异 35,404 像素，视觉清晰对称 | `S2-SNIPER-BLUR-VISUAL.md` |
| S3 | `feat/summary-copy-button` | 总结页顶部新增「复制战绩」纯文本摘要按钮 | `summary` 6/6 与内置字体测试通过，`10-summary.png` 排版整齐 | `S3-SUMMARY-COPY.md` |
| S4 | `fix/audit-p0-p1-fixes` | 全代码只读巡检修复 14 处 P0/P1 Bug 并补回归单测 | `scripts\check.ps1` **856/0/13**，`clippy -D warnings` 0 警告 | `S4-AUDIT-BUGFIXES.md` |

## 2. 终验数据

### 2.1 `m9-final` 15 场景 FPS（1920×1080，RTX 5060 Ti Vulkan）
- 录像载入：`387 ms`，地图载入：`815 ms`
- `01-first-person-t`：`513 FPS`（最慢 1% `2.9 ms`）
- `02-follow-ct`：`641 FPS`（最慢 1% `2.2 ms`）
- `03-picture-first-person-t`：`561 FPS`（最慢 1% `2.5 ms`）
- `04-picture-follow-t`：`629 FPS`（最慢 1% `2.0 ms`）
- `05-picture-first-person-ct`：`651 FPS`（最慢 1% `2.3 ms`）
- `06-map`：`1,315 FPS`（最慢 1% `1.1 ms`）
- `07-five`：`517 FPS`（最慢 1% `3.4 ms`）
- `08-replay`：`350 FPS`（最慢 1% `4.0 ms`）
- `09-utility`：`1,866 FPS`（最慢 1% `0.9 ms`）
- `10-summary`：`1,969 FPS`（最慢 1% `0.8 ms`）
- `11-library`：`4,423 FPS`（最慢 1% `0.5 ms`）
- `12-export`：`344 FPS`（最慢 1% `3.9 ms`）
- `13-exporting`：`473 FPS`（最慢 1% `4.3 ms`）
- `14-exported`：`826 FPS`（最慢 1% `1.9 ms`）
- `15-statistics`：`2,720 FPS`（最慢 1% `0.7 ms`）

### 2.2 38 开关全矩阵回归（原 37 项 + `hud-sniper_move_blur=false`）
- 结果：**38 / 38 全部 `exit=0`、`failure=''`、0 崩溃**（平均 `489.3 FPS`，最高 `573.2 FPS`，最低 `154.8 FPS` 出现在并发编译期间）。

### 2.3 像素回归（`compare_shots`）
- `wave1-verify` vs `m9-final`（M8a/M8b 纯重构）：`fix-1/2/3-first` 与 `fix-2/3-follow` 不同像素 **`0.000%`**（最大差 **`0`**）。
- `b5-depth-before` vs `m9-final`（跨 B5+Wave1+Wave2+Wave3）：`fix-*-first` 不同像素 ≤ **`0.029%`**，`fix-*-follow` ≤ **`0.435%`**。

### 2.4 `vendor/heatel`
- 4 个补丁反向校验全部 `exit 0`；测试 **`160 通过，0 失败`**（`lib` 103 + `hostile` 41 + `vtex` 16）。

### 2.5 最终全量检查与打包（M9 + S4）
- 全量检查 `powershell -ExecutionPolicy Bypass -File scripts\check.ps1`（隔离数据目录，2026-12-29）：
  - 格式：通过，2 秒
  - `clippy --workspace --all-targets --locked -- -D warnings`：通过，10 秒
  - 测试：通过，390 秒
  - 测试数量：**856 通过，0 失败，13 忽略**；真实数据文件夹未变化。
  - 注：M9 合入后（修复 S4 前）的检查记录为 **848 通过，0 失败，13 忽略**（2026-12-28）。
- 发布打包 `powershell -ExecutionPolicy Bypass -File scripts\package.ps1`（2026-12-29，含 M1–M9 与 S1–S4）：
  - 产物：`dist\demosight-v0.1.0.zip`（13,467,573 字节，SHA256：`a0f3435151bb42f029f807b504324e9567b51af0933ff54869c92d9ee0e884e0`）
  - 包内共 8 个文件：`demosight.exe`（31,652,864 字节）、`使用说明.txt`（9,052 字节，UTF-8 BOM）、`licenses/` 下 6 份许可文件（`heatel-LICENSE`、`heatel-THIRD-PARTY-NOTICES`、`LICENSE`、`OFL-Geist.txt`、`OFL-NotoSansSC.txt`、`THIRD-PARTY-NOTICES.md`）。
- 隐私与洁净核对：`Cargo.toml` 版本为 `0.1.0`，已跟踪 `.dem`/`.vpk`/`.vmdl_c`/`.vtex_c` 为 0，`docs/` 下 SteamID 命中为 0。

## 3. 仍需外部条件 / 真机人工完成

- 非 FACEIT 普通官匹录像验证
- AMD / Intel 显卡与双显示器全屏实测
- 真实窗口鼠标交互清单验收（Nuke 手动切层、改键 Esc、复制笔记/战绩粘贴、保存文件夹对话框、真实听感）
- Windows 代码签名（正式对外分发前评估）
