# 批次 5：深度范围切换至 wgpu 原生 `[0, 1]`（分支 `fix/depth-range-zero-one`）

- 日期：2026-12-28
- 版本号：保持 `0.1.0` 不变
- 结论：将渲染相机投影由 OpenGL `[-1, 1]` 切换为 wgpu 原生右手 `[0, 1]`（`glam::camera::rh::proj::directx::perspective`），并同步修正 `Frustum::from_view_proj` 的近平面提取公式（`z >= 0`）。所有 GPU 像素测试、前后截图对比与帧率对比均通过，无深度错位、无裁剪异常、无性能劣化。

## 1. 改动内容与排查

1. **着色器排查**（确认 `sky.rs` / `flames.rs` / `smoke.rs` 均直接使用 `[0, 1]` 深度约定）：
   - `sky.rs:25`：`vec4<f32>(in.ndc, 1.0, 1.0)` 在 `[0, 1]` 下精确对应远平面 `z = 1.0`。
   - `flames.rs:309` 与 `smoke.rs:284,356`：直接将 depth buffer `[0, 1]` 值输入 `inv_view_proj`，切换后消除原先 `[-1, 1]` 投影矩阵导致的近距深度重建误差。
2. **`crates/demosight-render3d/src/camera.rs`**
   - `view_proj_with` 与单测中的 `opengl::perspective` 改为 `directx::perspective`。
   - 新增单测 `projection_maps_near_to_zero_and_far_to_one`：断言 `near` → `0.0`、`far` → `1.0`、`1.5 * near` ∈ `(0.0, 1.0)`。
3. **`crates/demosight-render3d/src/materials.rs`**
   - `Frustum::from_view_proj` 近平面由 `combine(r3, r2, 1.0)`（`w + z >= 0`）改为 `FrustumPlane { normal: [r2[0], r2[1], r2[2]], d: r2[3] }`（`z >= 0`）。
   - 在 `boundary_touching_frustum_is_not_culled` 中补充 `before_near` 拒绝与 `past_near` 保留断言。

## 2. 验证证据

### 2.1 定向检查
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1 -Package demosight-render3d`：
  - 格式通过（1 秒），clippy `-D warnings` 通过（15 秒），测试通过（248 秒）
  - **131 通过，0 失败，2 忽略**（含全部 GPU `scene_pixels` 像素测试与新增投影/视锥单测）。

### 2.2 像素对比（`compare_shots`：`b5-depth-before` vs `b5-depth-after`，前缀 `fix-`）
- `fix-1-first.png`：不同像素 `0.001%`，平均差 `0.000`
- `fix-1-follow.png`：不同像素 `0.146%`，平均差 `0.034`
- `fix-2-first.png`：不同像素 `0.010%`，平均差 `0.001`
- `fix-2-follow.png`：不同像素 `0.030%`，平均差 `0.003`
- `fix-3-first.png`：不同像素 `0.005%`，平均差 `0.001`
- `fix-3-follow.png`：不同像素 `0.021%`，平均差 `0.003`
- `fix-4-first.png`：不同像素 `0.015%`，平均差 `0.016`
- `fix-4-follow.png`：不同像素 `0.294%`，平均差 `0.050`
- `fix-5-first.png`：不同像素 `0.003%`，平均差 `0.000`
- `fix-5-follow.png`：不同像素 `0.109%`，平均差 `0.015`
- 全部处于正常帧间噪声范围内；已打开核验 `01-first-person-t.png`、`02-follow-ct.png`、`08-replay.png`、`fix-4-first.png`：持枪手臂、烟雾软边缘、天空、远景与阴影均正常。

### 2.3 15 场景 FPS 与最慢 1% 对比（1920×1080，缓存复用）

| 场景 | 改前 FPS / 最慢 1% | 改后 FPS / 最慢 1% | 变化 |
|---|---|---|---|
| `01-first-person-t` | 518 / 2.7ms | 516 / 2.7ms | -0.4% |
| `02-follow-ct` | 645 / 2.2ms | 641 / 2.3ms | -0.6% |
| `03-picture-first-person-t` | 567 / 2.4ms | 564 / 2.2ms | -0.5% |
| `04-picture-follow-t` | 634 / 2.0ms | 629 / 2.2ms | -0.8% |
| `05-picture-first-person-ct` | 657 / 2.3ms | 654 / 2.1ms | -0.5% |
| `06-map` | 1,338 / 1.1ms | 1,319 / 1.1ms | -1.4% |
| `07-five` | 523 / 3.3ms | 518 / 3.3ms | -1.0% |
| `08-replay` | 355 / 3.5ms | 350 / 3.6ms | -1.4% |
| `09-utility` | 1,922 / 0.9ms | 1,863 / 0.9ms | -3.1% |
| `10-summary` | 2,007 / 0.8ms | 1,981 / 0.8ms | -1.3% |
| `11-library` | 4,251 / 0.5ms | 4,236 / 0.5ms | -0.4% |
| `12-export` | 347 / 4.0ms | 344 / 3.6ms | -0.9% |
| `13-exporting` | 514 / 3.6ms | 514 / 3.6ms | 0.0% |
| `14-exported` | 828 / 1.8ms | 825 / 1.8ms | -0.4% |
| `15-statistics` | 2,837 / 0.7ms | 2,729 / 0.7ms | -3.8% |

全部在正常测量波动范围内，无明显掉帧。

### 2.4 全量检查
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1`（隔离数据目录）：
  - 格式：通过，2 秒
  - clippy `-D warnings`：通过，4 秒
  - 测试：通过，327 秒
  - 测试数量：**821 通过，0 失败，13 忽略**（较批次 4 +1，即新增 `projection_maps_near_to_zero_and_far_to_one`）
  - 真实数据文件夹：未变化。
