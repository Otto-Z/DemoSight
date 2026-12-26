# 大狙开镜、单双倍镜与准星修复

- 分支：`fix/sniper-scope-crosshair`（从 `33545d4` TODAY-CLEANUP 切出）
- 结论：主界面第一人称开镜现在会画狙击镜筒（黑色圆外遮罩 + 羽化边缘 + 2px 黑色十字线），一镜、二镜都画且随相机 FOV 正常放大；AUG / SG 553 开镜画绿色镜内点（可跟玩家准星颜色与 `scope_dot_scale`）；未开镜的准星按 CS2 2026-09 之后的整像素规则重写并居中到画面瞄准点；导出视频与主界面共用同一套镜筒/准星绘制。全部检查通过（816 通过 / 0 失败 / 13 忽略）。

## 改前基线（为什么之前不对）

- **缩放本身是好的**：`app.rs::sync_camera → aim_camera → apply_first_person → vertical_fov_rad_for_state(is_scoped, fov)`。离屏截图确认 AWP 一镜 `fov=40`、二镜 `fov=10`，SSG 08 一镜 40、二镜 15，SCAR-20 40/15，AUG 45（单镜）。开镜时第一人称手臂/枪由 `viewmodel_of` 隐藏。
- **主界面开镜什么都不画**：`crates/demosight-app/src/review/stage.rs::draw_crosshairs` 只在 `figure.alive && !figure.scoped` 时画玩家准星，`scoped` 后直接跳过，没有任何镜筒或镜内准星。基线截图 `.demosight-local/night/scope-before/awp-zoom1.png` 四角仍是场景、准星处无叠加。
- **只有导出视频画镜**：`clip_overlay.rs::paint_scope` 半径 `0.49h`、1px 线贯穿整幅，与参考不符，主界面未调用。
- **准星几何不是 CS2 的整像素系统**：旧 `crosshair_geometry` 用浮点矩形/圆、描边宽 `thickness.max(2)+2`、中心点是半径 `thickness*0.5` 的圆。实测 `Player A` 未开镜准星（青色）在中心附近只有 6 个像素呈不对称怪形；`Player B` 步枪准星不居中。

## 参考与口径

- 准星：`setposgg/cs2-crosshair`（取自 CS2 1.41.9.0 客户端 `client.dll`、`csgo_crosshair.vfx`，2026-10-08），见 `src/crosshair.ts`、`src/renderers.ts` 与 `docs/crosshair.md`。要点：尺寸是作者在 `screen_height` 下的整像素，换分辨率按高度比缩放后四舍五入（正尺寸至少 1、负 gap 至多 -1、0 保持 0），宽度无关；中心 `(floor(w/2), floor(h/2))`；线 `t` 像素厚覆盖中心前 `ceil(t/2)`、后 `floor(t/2)`；Cross 四臂；Ring 外半径 `gap+thickness`（gap<1 算 1）、宽 `thickness-1` 至少 1；StaticSquare 四边围 `gap` 方孔；StaticQuad 是四段弧；Dot 是 `thickness` 见方的方块；描边 1px（Full 四边，Half 仅上/左），所有描边在填充之下。
- 镜筒：Valve 官方 SSG 08 预告帧 `.demosight-local/night/ref/valve-ssg-scope.webp`（1560×878）实测半亮半径约 `0.391h`、软边约 `0.37h–0.41h`、黑线约 2px；csgamer 1920×1080 AWP 对照帧 `.demosight-local/night/ref/scope-compare.jpg` 实测半亮半径约 `0.410h`、2px 黑线、中心十字无洞。取 **半亮半径 `0.40h`，羽化半宽 `0.02h`，线宽 2px@1080p**（随画面高度按整数像素取整，至少 1px）。
- AUG / SG 553 镜内点：csbepro 截图 `.demosight-local/night/ref/CS2-Scope-Dot-Default-Color.jpg`（1075×715）实测默认绿色约 `(158,255,136)`，亮核直径约 7px@1080p；`cl_ironsight_dot_scale` 默认 1、范围 0.1–2；`cl_ironsight_usecrosshaircolor` 决定是否用玩家准星颜色。`demo21` 的 70 余份准星码中 `scope_dot_scale` 有 0.1 / 0.97 / 1.01 / 1.05 / 1 等值，确有非默认值。
- 注意：以上为社区/公开参考帧测量，不是 Valve 官方数值；未读 CS2 进程或安装目录。

## 改了什么

- `crates/demosight-render3d/src/hud.rs`
  - `crosshair_geometry` 按上述整像素规则重写：`Sizes`（按高度比缩放并 `round_away`，保留“设过的正值至少 1、负 gap 至多 -1”）、`Builder`（`rect`/`dot`/`cross`/`ring`/`arcs`/`square`/`outline`）。所有矩形是整像素；描边层在前、填充层在后；Dot 为方块；Ring/Arc 的 `radius` 统一为**外半径**、`thickness` 为环宽；`Half` 描边只向上/左并偏移 0.5px；`StaticQuad` 四段弧按 `split_size_ratio` 取 0–90°，描边弧按像素软化。`bounds` 对环/弧/点取外半径。
  - 旧测试全部保留并通过；新增整像素对照测试（1920×1080 静态十字四臂坐标、奇偶厚度、T 型、半描边、点、圆环、方块、四段弧、不同分辨率缩放、透明描边颜色）。
- `crates/demosight-render3d/src/scope.rs`（新）
  - `ScopedSight::{Sniper, Dot{color,diameter,scale}}`、`SniperScope`（`for_picture(center, height)`、`transmission(distance)` 平滑衰减、`reticle_rects` 两条贯穿整幅的黑线在中心相交）、`ScopeDot`、`SightOverlay`。常量 `SNIPER_SCOPE_RADIUS=0.40`、`SNIPER_SCOPE_FEATHER=0.02`、`SNIPER_RETICLE_WIDTH=2.0`、`DEFAULT_SCOPE_DOT_COLOR=[158,255,136,255]`、`DEFAULT_SCOPE_DOT_DIAMETER=7.0`。含 5 个单测。
  - `crates/demosight-render3d/src/lib.rs` 增加 `pub mod scope;`。
- `crates/demosight-domain/src/weapon.rs`
  - 抽出 `core_name`，`classify_weapon` 行为不变；新增 `is_ironsight_weapon`（`aug` / `sg556` / `sg553`，含 `weapon_`、`item_` 前缀与大小写）。新增单测。
- `crates/demosight-app/src/sight.rs`（新）
  - `AimView::{None, Crosshair, Sight}` 与 `aim_view(scoped, weapon, crosshair)`：存活第一人称下，开镜的狙击枪（`WeaponCategory::Sniper`：AWP/SSG 08/SCAR-20/G3SG1）画镜筒；开镜的 AUG/SG 553 画点（`scope_dot_use_crosshair_color` 为真用玩家准星色，否则默认绿；大小乘 `scope_dot_scale`）；未开镜狙击枪不画准星（游戏行为）；其余武器画玩家准星；开镜的未知武器不画。
  - `paint_sight(painter, picture, aim, sight)`：按 `pixels_per_point` 把画面映射到物理像素；狙击镜画一个 160 段、12 环渐变的黑色三角网格（内圈全透、`radius±feather` 平滑到全黑、外圈全黑），再画两条整像素黑色十字线；AUG 点画实心圆。全程裁剪到 `picture`。
  - 8 个单测：`aim_view` 分类与颜色/缩放规则；用 egui 离屏 `run_ui` 检查真实输出形状（遮罩网格顶点全黑且带 alpha 渐变、清晰内圈半径 = `radius-feather`、两条黑线宽 2 物理像素且交于瞄准点、整像素对齐、裁剪矩形、队友小窗以自己中心为瞄准点、AUG 点为 1 个圆且无网格、点准星为方块、玩家准星四臂整像素且围绕瞄准点）。
- `crates/demosight-app/src/hud.rs`
  - 新增 `paint_crosshair_at(painter, picture, aim, spec)`：按物理像素生成几何并平移到 `aim`（整像素取整以保持像素网格），用 `Rect` 画方块/矩形、用环形填充网格画 Arc、Ring 画成环带；`paint_crosshair` 改为调用它。旧 `paint_crosshair` 的 HUD 入口与开关判断保留。
- `crates/demosight-app/src/review/figure.rs` / `review/stage.rs`
  - `Figure` 新增 `weapon_key: Option<String>`（来自 `TickStore` 的 `active_weapon` 原始名，`weapon` 仍是显示标签）。
  - `draw_crosshairs`：第一人称下对主画面、并排双画面与五画面小窗都按各自 `picture.place`/`picture.aim` 绘制；狙击枪开镜不依赖准星码；`AimView::Sight` 不受“准星”开关影响（镜筒/镜点属于武器），`AimView::Crosshair` 仍受 `hud_settings.crosshair_enabled` 控制。
- `crates/demosight-app/src/clip_overlay.rs`
  - 删除旧的 `paint_scope`（0.49h 粗环 + 1px 通幅线）与重复的准星绘制；`paint_aim` 复用 `aim_view`/`paint_sight`/`paint_crosshair_at`，在闪白与 HUD 之前绘制；保留 `first_person && alive` 判断。新增 2 个单测覆盖导出路径（AWP/SSG/SCAR 一镜二镜都画镜筒与 2 条黑线；AUG 只画点；未开镜狙击无准星；死亡/非第一人称无叠加；未开镜步枪 8 个整像素矩形）。
- `crates/demosight-app/src/lib.rs` 注册 `pub mod sight;`。
- 未改动 `demosight-testkit`、`b3` 统计或旧测试期望；`CrosshairPrimitive` 的四个变体不变，`demosight-testkit` 的计数代码照常编译。

## 验证

### 1. 全量检查

`.\scripts\check.ps1`（隔离数据目录，最终代码）：

- 格式：通过，1 秒
- clippy：通过，4 秒
- 测试：通过，323 秒
- 测试数量：通过 816，失败 0，忽略 13
- 全部通过，未报告真实数据文件夹变化。

（改前基线见 `docs/batches/TODAY-CLEANUP.md`：790 通过 / 0 失败 / 13 忽略；本次新增 26 个单测。）

### 2. 真实录像离屏截图（无窗口 `screens.exe`，1920×1080，`demo21.dem` de_mirage）

截图在 `.demosight-local/night/scope-final2/`（与 `scope-final/` 逐字节一致；`.demosight-local/` 不入库）：

| 场景 | 选手 / tick | 状态 | 改后实测 |
|---|---|---|---|
| `awp-zoom1` | Player A / 37450 | AWP 一镜 fov 40 | 四角纯黑，镜内场景可见；十字线在 x=747,748 与 y=467,468 两行/两列（2px），交于瞄准点 |
| `awp-zoom2` | Player A / 38210 | AWP 二镜 fov 10 | 同上 2px 十字；镜内画面明显比一镜更近（同一镜筒位置，只有场景放大） |
| `awp-zoom1-same` / `awp-zoom2-same` | Player A / 38200 / 38205 | 同一角度，二镜切换前后 | 两帧镜筒半径、十字线位置一致；圆内世界画面不同（一镜见整扇门，二镜只见近处木板） |
| `awp-hip` | Player A / 37420 | AWP 未开镜 | 与改前相比仅准星处 18 个像素变化：原 6 个青色像素及抗锯齿边消失（游戏里大狙未开镜不显示准星），四角无黑遮罩 |
| `awp-follow` | Player A / 38210 | 跟随视角 | 与改前截图逐字节相同，不画镜筒 |
| `ssg-zoom1` / `ssg-zoom2` | Player C / 113390 / 113500 | SSG 08 一镜 fov 40、二镜 fov 15 | 四角黑，2px 十字在 x=747,748、y=467,468；二镜画面更近 |
| `ssg-player-b-zoom2` | Player B / 80660 | SSG 08 二镜 | 同上，2px 十字 |
| `rifle-hip` | Player B / 75300 | 步枪未开镜 | 青色十字四臂对称居中：横向 x 偏移 `-9..-4` 与 `3..8`，纵向 y 偏移 `-9..-4` 与 `3..8`，每臂 6×2 像素、gap 3、描边 1px 整圈（与 CS2 整像素规则及该玩家准星码一致）；改前只有不对称怪形 |
| `awp-player-d-zoom1` | Player D / 38200 | 另一名 AWP 玩家一镜 | `.demosight-local/night/scope-extra-after/`，正常显示镜筒 |
| `ssg-hip` | Player C / 113370 | SSG 08 未开镜 | `.demosight-local/night/scope-extra-after/`，无镜筒、无准星 |

- 镜筒边缘：`awp-zoom1` 沿 10° 射线在半径约 410–455px 从清晰平滑降到纯黑（`0.40h=432px` 半亮，`±0.02h` 羽化），圆外左上/右上/左侧/右侧采样纯黑；`scope_analyze.py` 显示改前四角没有叠加暗像素、改后角落和圆外为黑。
- 一镜/二镜/未开镜三态由 `TickStore` 的 `is_scoped` 与 `fov` 驱动，截图里 UI 底部状态也显示“开镜”。

### 3. AUG（`demo12.dem` de_anubis，Player E，`.demosight-local/night/scope-aug-after/`）

- `aug-hip` tick 21060：未开镜，绿色玩家准星（[0,255,66]）在瞄准点附近正常显示。
- `aug-zoom` tick 21080：开镜，瞄准点出现 33 个绿色像素的圆点，颜色 `(158,255,136)`，亮核直径约 7px（与参考帧一致），不画狙击镜筒。
- `aug-zoom-b` tick 22700：第二段开镜，同样画点。
- 补充：`aug-zoom` 的 tick 与 `scope_probe` 记录的 AUG 开镜段一致（21068..21093）。

### 4. HUD“准星”开关（隔离数据目录写入 `hud-settings.json` 仅 `crosshair_enabled=false`，`.demosight-local/night/scope-switch-off/` 与 `scope-aug-switch-off/`）

- AWP 一镜、二镜截图与开关打开时逐字节相同；AUG 开镜同样相同：镜筒/镜内点属于武器，不受玩家准星开关影响。
- `rifle-hip-off`：青色准星像素 0 个，玩家准星随开关隐藏；`awp-hip-off` 与打开时相同（本来就没有准星）。

### 5. 2560×1440（`.demosight-local/night/scope-final-1440p/`，窗口 1969×1108 点，`ppp=1.3`）

- `awp-zoom1`：十字线 3px 宽（`2×1440/1080=2.67→3`），圆外为黑；镜筒半径随画面高度增大。
- `rifle-hip`：玩家准星按整像素规则缩放：每臂 8×3 像素、gap 4、描边 1px，仍居中于瞄准点（与 `6×2 / gap 3` 的 1080p 结果成比例）。

### 6. 导出视频路径

- 没有实际导出并观看 mp4；导出路径通过 `clip_overlay::tests` 在 egui 离屏上下文运行真实 `paint_aim` 验证形状（见上）。`paint_aim` 与主界面 `paint_sight`/`paint_crosshair_at` 是同一函数。

## 未验证 / 限制

- 没有在真实窗口里用鼠标操作，也没有与 CS2 游戏内同 tick 截图逐像素对照；镜筒半径、羽化、线宽、默认绿点颜色/大小来自公开参考帧测量，不是官方数值。
- 没有实现 CS2 的动态不准度圈（`cl_sniper_show_inaccuracy`，2025-10 起的狙击镜内动态圈），也没有读取玩家的 `cl_crosshair_sniper_width` 自定义线宽（demo 不携带该 cvar，固定 2px@1080p）。
- 动态准星不模拟移动/开火扩散，按静止形状绘制（与改前行为一致，只把几何改成整像素）。
- SG 553 开镜与 SCAR-20 开镜只有单测覆盖，本次没有在真实 demo 中找到对应开镜画面；G3SG1 仅有单测。
- 五画面小窗里的开镜绘制由单测（裁剪到小窗、以各自 `aim` 为中心）覆盖，没有找到五画面里恰好有队友开镜的截图场景。
- AUG/SG 553 镜内只画点，不画镜框或额外放大；demo 中 AUG 开镜时 `fov=45` 的轻微放大由相机原有 FOV 逻辑负责。
- 临时诊断示例 `crates/demosight-app/examples/scope_probe.rs` 已删除；测量脚本与截图都在 `.demosight-local/night/`（gitignore），不入库。
