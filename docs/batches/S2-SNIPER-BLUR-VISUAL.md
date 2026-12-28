# S2 — M5 狙击镜移动模糊真实 Demo 离屏视觉证据

## 结论

通过真实录像（`demo21.dem`，只读）在离屏 `egui + wgpu` 宿主中采集 4 张截图并逐像素比对，`demosight-render3d::scope` 与 `demosight-app::sight` 的狙击镜移动模糊表现符合预期：

- 急停静止开镜（`speed_xy = 7.10 < 34.0`）：即使开启 `sniper_move_blur = true`，计算模糊度仍为 `0.0000`，十字准星保持锐利 2 px 黑线。
- 移动开镜（`speed_xy = 149.77 >= 150.0` 近似满值）：开启模糊时 `blur = 1.0000`，准星周围呈现对称、柔和的多层半透明扩散光晕，核心黑线略微柔化；关闭开关后 `blur = 0.0000`，准星立即恢复锐利实线。
- 分辨率缩放：1920×1080 与 2560×1440 下均按高度比例缩放，边缘羽化与模糊带对称自然。
- 无需修改 `crates/demosight-render3d/src/scope.rs`。

## 采集方式

- 新增离屏示例：`crates/demosight-app/examples/sniper_blur_shot.rs`
- 数据隔离：启动前将 `app_data_dir` 与 `LOCALAPPDATA` 指向 `.demosight-local\s2-data`（未触碰真实用户目录）。
- 样本扫描：`TickStore` 范围 `1..=145948`，共扫描到 `8562` 个未致盲（`flash <= 0.05`）的狙击步枪开镜采样点（不输出任何玩家名或 SteamID）。
- 输出目录（未提交）：`.demosight-local\night\s2-sniper\`

## 实测数据

| 截图 | 分辨率 | 时刻 | Tick | 武器类别 | `speed_xy` | `flash` | 开关 | `blur` |
| --- | --- | --- | ---: | --- | ---: | ---: | --- | ---: |
| `still-1080p-blur-on.png` | 1920×1080 | still | 35909 | `Sniper` | 7.10 | 0.000 | `true` | 0.0000 |
| `moving-1080p-blur-on.png` | 1920×1080 | moving | 88265 | `Sniper` | 149.77 | 0.000 | `true` | 1.0000 |
| `moving-1080p-blur-off.png` | 1920×1080 | moving | 88265 | `Sniper` | 149.77 | 0.000 | `false` | 0.0000 |
| `moving-1440p-blur-on.png` | 2560×1440 | moving | 88265 | `Sniper` | 149.77 | 0.000 | `true` | 1.0000 |

## 像素差分（`moving-1080p-blur-on.png` vs `moving-1080p-blur-off.png`）

- 准星中心 240×240 区域变化像素：`9200`
- 全图变化像素：`35404`
- 最大通道差值：`157`

## 视觉检查记录

- `still-1080p-blur-on.png`：镜筒圆形羽化平滑，十字准星锐利连续，无模糊拖影。
- `moving-1080p-blur-on.png`：准星水平与垂直线均被柔和、对称的半透明宽带包围，中心交汇处自然过渡，不遮挡目标识别。
- `moving-1080p-blur-off.png`：与开启帧同一 Tick 视角完全一致，仅准星恢复锐利黑线，证明开关生效且无副作用。
- `moving-1440p-blur-on.png`：2K 分辨率下镜筒与模糊带厚度按高度比例放大，清晰无锯齿。

## 未覆盖项

- 仅对 `demo21.dem` 进行了单录像实测，未额外扫描多张地图。
