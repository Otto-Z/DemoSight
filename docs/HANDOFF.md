# 交接文档：现状、后续发展和具体操作

更新于 2026-12-28（**DemoSight v0.1.0**）。读者是没有任何背景的下一个开发者或 AI。
规则在根目录 `AGENTS.md`，两份都要先读。这里写的都是已经确认过的事；没有确认的会直接写“没有确认”。

---

## 1. 目标

DemoSight 是一个独立于 CS2 的 Rust 程序，用 2D 和 3D 观看并复盘 CS2 比赛录像（`.dem`）。

- 优先级：先能正常观看，再流畅，然后才是功能。
- 全部用 Rust。
- 只保留可用的东西，不要为了“完整”堆功能。
- 不锁定某位玩家的视角，因为也要看队友；要能快速换选手。
- 核心复盘功能：回合和关键时刻跳转、快速换选手、死亡回放、道具复盘、每局总结、笔记、跨场统计、导出视频。

历史教训：自动检查全过不等于实际画面正确，涉及渲染与界面的改动都要看真实离屏或窗口截图。

---

## 2. 现状（v0.1.0）

已由原 `Otto Demo CS2 v0.02` 完整集成并全项目统一改名为 **DemoSight v0.1.0**：

- 全项目 15 个 crate 已重命名为 `crates/demosight-*`，主程序为 `demosight.exe`，窗口标题 `DemoSight v0.1.0`。
- 用户数据目录迁移至 `%LOCALAPPDATA%\DemoSight\`；首次启动检测到旧版 `%LOCALAPPDATA%\OttoDemoCs2\` 时，仅复制用户设置、笔记和历史记录（跳过大缓存与日志，不删旧目录）。
- 环境变量以 `DEMOSIGHT_*` 为主，并保留 `OTTO_*` 向后兼容回退。

已合并进来的功能与修复（证据在 `docs/batches/`）：

| 做了什么 | 记录 |
|---|---|
| v0.02 基准（全屏、光影/雾、装备值/刀名、缓存自动清理、性能与 8 场录像核对） | `V002.md` |
| 夜间任务 N0–N15 与次日修复（每回合经济与买枪类型、线性空间 mipmap、笔记全量复制、混音优先级淡出、渲染绑定组缓存、改键固定键保护、高版本配置拒写保护） | `NIGHT.md` |
| 每局总结增加“闪到队友”列、明细与使用说明 | `SUMMARY-FLASH.md` |
| 代码整理加固（带修饰键绑定不再误判固定键占用、u64 版本号防截断绕过保护、PS 5.1 UTF-8 BOM、debug 离屏示例崩溃修复） | `TODAY-CLEANUP.md` |
| 大狙一镜/二镜镜筒与 2px 十字线、AUG/SG 553 镜内点、CS2 整像素准星重写、导出与主界面共用绘制 | `SCOPE-CROSSHAIR.md` |
| 播放期间观看的选手阵亡后自动切到下一位存活选手 | `DEATH-AUTO-SWITCH.md` |
| Nuke 两层职业录像验证与多层雷达实体范围拟合修复 | `NUKE-DEMO.md` |
| B1：补齐 Nuke 6 个中文点位名，过滤总结页自身/攻击者/同队/同阵营助攻 | `B1-NUKE-ASSISTS.md` |
| B2：全场击杀按段导出为多个 MP4（复用单 `ClipSession`、防覆盖、取消保留前序文件） | `B2-EXPORT-KILL-SEGMENTS.md` |
| B3：清理不再启动的旧自动分析界面/数据/路由死模块（共 2,983 行，解除 `demosight-app` 依赖） | `B3-REMOVE-LEGACY-ANALYSIS.md` |
| B4：跨场统计补齐「每回合击杀」与「爆头率」（12 项，`RECORD_VERSION` 保持 2） | `B4-HISTORY-KILLS-HS.md` |
| B5：深度范围切换为 wgpu 原生 `[0, 1]`（`directx::perspective` + 视锥近平面） | `B5-DEPTH-RANGE.md` |
| B6：脱敏诊断摘要复制、打开日志文件夹入口、Windows 第三方许可核对与打包验收 | `B6-RELEASE-READINESS.md` |
| M1：倒地尸体穿墙改善（15.4% → 0.5%，-96.8%） | `M1-FALLEN-CLIPPING.md` |
| M2：侧跑/斜跑/倒退方向片段时长混合校准 | `M2-STRAFE-SLIDE.md` |
| M3：sRGB 线性 mip LUT 加速（9.62×）与渲染热路径优化 | `M3-PERF-MIP-LUT.md` |
| M4：16 张本地官方竞技地图与 10 场样本点位名全量体检 | `M4-ALL-MAPS-AUDIT.md` |
| M5：大狙开镜移动模糊视觉反馈（主界面与导出共用，附开关） | `M5-SNIPER-BLUR.md` |
| M6：批量导出新增「全场多杀（2K+，每段一个文件）」快捷项 | `M6-EXPORT-MULTIKILL.md` |
| M7：10 场样本全检、600 次跳转长跑 `soak`（0 泄漏）与畸形输入单测 | `M7-SOAK-AND-ROBUSTNESS.md` |
| M8a / M8b：拆分 `app.rs` 与 `render3d/src/lib.rs` 巨型文件（零行为变更） | `M8A-SPLIT-APP.md` / `M8B-SPLIT-RENDER3D.md` |
| S1：修复 `ClipPlan::new` 极端 `end_tick` 溢出隐患并补单测 | `S1-CLIP-PLAN-SAFETY.md` |
| S2：大狙移动模糊真实录像（`demo21`）离屏对比取证 | `S2-SNIPER-BLUR-VISUAL.md` |
| S3：总结页新增一键「复制战绩」纯文本摘要 | `S3-SUMMARY-COPY.md` |
| S4：全代码只读巡检与 14 处 P0/P1 修复（脚步声 OOB、A-B 循环、HiDPI、热键重置、GPU 断连、UTF-16 注册表、同 tick 伤害、visibility、MSAA 火焰 NaN、音频 NaN、缓存 OOM/溢出、skinned 槽位别名） | `S4-AUDIT-BUGFIXES.md` |
| S5：枪械掉落声音修复（恢复缺失的距离衰减曲线、按 `impact_speed` 曲线缩放音量、physics 防抖） | `S5-AUDIO-WEAPON-DROP.md` |
| S6：准星精度与回退修复（`StaticCross`/`DynamicQuad` 负 gap、`LegacyV1` +4 偏置、早期 tick 与缺码默认十字回退） | `S6-CROSSHAIR-FIX.md` |
| S7：CS2 体积烟雾弹重做（重力下沉、T/CT 微色调、HE 手雷炸烟开洞、三层云团自阴影与锐化边缘） | `S7-CS2-SMOKE.md` |
| S8：半透明 POV 键鼠浮层（可展开原急停详情）、顶部 5s/10s 拆包进度条与红绿判断、闪光默认 45% 半白（可调）+ 倒计时、顶部状态堆叠防重叠 | `S8-POV-HUD-DEFUSE-FLASH.md` |
| M9：全工作区、38 开关矩阵、终验截图、打包与总报告 | `MARATHON-SUMMARY.md` |

已知不足：

| 不足 | 说明 |
|---|---|
| 没有非 FACEIT 的普通匹配录像核对 | 已有 8 场 FACEIT（Mirage/Dust2/Anubis/Inferno）和 2 场职业 Nuke |
| 只在一台电脑上测过 | RTX 5060 Ti，单显示器；AMD/Intel 显卡与双显示器未测 |
| 倒地悬崖边缘极少数情况 | 9 场 1,403 具尸体已降至 7 具（0.5%），剩余 6 具为高差坠落墙边需 >32u 推离 |
| 光照和游戏不完全一样 | 颜色接近，未逐点对照 |

---

## 3. 代码地图

```text
crates/
  demosight-domain     基础类型和坐标换算：Tick、WorldPoint、ViewAngles、Flame。不依赖别的 crate
  demosight-demo       读录像。TickStore 是每个 tick 的玩家数据，含 events/fires/loose/places/cache
  demosight-playback   回放时钟、快捷键表
  demosight-map2d      2D 图层
  demosight-assets     只读 CS2 文件：地图、材质、天空、远景、模型、动画、碰撞、声音定义、地图缓存
  demosight-render3d   wgpu 渲染：拆分自 `lib.rs`（`types`、`textures`、`pipelines`、`scene_upload`、`frame_render`、`tests`）+ `lighting`、`camera`、`hud`、`smoke`、`flames`、`materials`、`scope`、`skinning`、`sky`、`world`
  demosight-audio      混音、空间声、时间线
  demosight-analysis   赛后分析指标（定义见 docs/metrics.md）
  demosight-review     每局数据：回合、首杀、补枪、残局、道具、KAST、经济
  demosight-history    跨场统计，每场一个 JSON 小文件
  demosight-clip       导出视频：纯 Rust H.264、AAC、MP4
  demosight-platform   Windows 相关：找 Steam、设置、旧目录迁移、热键、窗口
  demosight-logging    日志和崩溃报告
  demosight-app        程序本身（`app/` 拆为 `mod`、`background`、`scene_sync`、`practice`、`camera_sync`、`tests`；`review/` 界面；`sight.rs`；`clip_export.rs`）
  demosight-testkit    工具，不进安装包
vendor/heatel          读 Source 2 文件的 MIT 库
```

数据流：`.dem` → `demosight-demo`（`DemoDocument` + `TickStore`）→ `app.rs` 每帧取当前 tick 计算姿势与物件 → `demosight-render3d` 绘制；`review/` 负责界面与交互。

---

## 4. 开发环境和命令

环境：Windows 10/11，Rust MSVC 工具链（`rust-toolchain.toml` 固定）。

```powershell
# 编译并打开
cargo run -p demosight-app --release --bin demosight

# 格式、clippy、测试（自动隔离数据目录到 .demosight-local\night\testdata）
powershell -ExecutionPolicy Bypass -File scripts\check.ps1
powershell -ExecutionPolicy Bypass -File scripts\check.ps1 -Package demosight-app

# heatel 单独测
cargo test --manifest-path vendor/heatel/Cargo.toml --target-dir target/heatel --lib --test hostile --test vtex

# 不开窗口截图与量帧率，结果在 .demosight-local\night\<名字>\
powershell -ExecutionPolicy Bypass -File scripts\shots.ps1 -Name try1

# 打包发布：dist\demosight-v0.1.0.zip
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

注意：

- `DEMOSIGHT_SAMPLES`（或旧 `OTTO_SAMPLES`）指向测试录像目录；默认优先 `%USERPROFILE%\DemoSightSamples`，不存在时回退 `%USERPROFILE%\OttoSamples`。
- **不要直接运行 `cargo test`**，除非先把 `LOCALAPPDATA` 指到临时目录；`scripts\check.ps1` 会自动隔离并核对真实 `%LOCALAPPDATA%\DemoSight` 与 `%LOCALAPPDATA%\OttoDemoCs2` 是否未变。
- CS2 运行时不要编译、画图或测试，以免影响游戏帧率。
- FACEIT 反作弊开着时可能拦截播放器窗口；请正常退出反作弊后再开窗口测试，禁止任何绕过手段。

---

## 5. 缓存版本

| 缓存 | 常量 | 现在 | 扩展名 / 魔数 |
|---|---|---|---|
| 录像 | `demosight-demo/src/cache.rs` `CACHE_FORMAT_VERSION` | 12 | `.dscache` / `DSCACH01` |
| 地图 | `demosight-assets/src/map_cache.rs` `MAP_CACHE_FORMAT_VERSION` | 29 | `DSMAP001` |
| 分析 | `demosight-analysis/src/cache.rs` `ANALYSIS_FORMAT_VERSION` | 3 | `.dsanalysis` / `DSANALY2` |
| 跨场记录 | `demosight-history/src/record.rs` `RECORD_VERSION` | 2 | JSON |

---

## 6. 后续方向

1. 收集用户反馈（地图、回合、截图、显卡、Windows 版本、日志；可在「设置 → 文件夹」一键复制脱敏诊断摘要与打开日志文件夹）。
2. 补测非 FACEIT 的普通官匹录像，以及 AMD/Intel 显卡和双显示器全屏。
3. 真实窗口鼠标交互清单验收（Nuke 手动切层、缩放拖动地图、改键按 Esc、复制笔记/战绩粘贴、F11 全屏、系统保存文件夹对话框、真实听感）。
4. 若有需要，进一步评估高差坠落墙边的倒地推离上限。
5. 公开发布前的 Windows 代码签名评估。
6. 巡检发现的 4 项安全性能优化候选（按需排期）：
   - `demosight-assets/src/animation.rs`：缓存 `(NmSkeleton, ModelSkeleton)` 骨骼索引映射（`skin_palette` / `skin_by_name`），减少每帧字符串比较。
   - `demosight-render3d/src/frame_render.rs`：`render_view` 内复用单次 `CameraPose` / `view_proj`，避免 Follow 模式下重复 BVH 射线查询与 `Camera` 克隆。
   - `demosight-analysis/src/metrics/engagement.rs`：`compute_engagements` 预计算 `round_by_tick` 与列索引，消除内层线性扫描与 `display_key` 堆分配。
   - `demosight-clip/src/yuv.rs`：`from_rgba` 合并为单遍双行融合扫描，降低导出时内存读带宽。
