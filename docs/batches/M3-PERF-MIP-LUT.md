# 批次 M3：线性光 mipmap 查找表加速与每帧热路径去分配（分支 `perf/mip-lut-and-render-hotpaths`）

- 日期：2026-12-28
- 版本号：保持 `0.1.0` 不变
- 结论：将 `generate_mip_chain` 中的逐像素 `f32::powf` 替换为静态 `OnceLock` 查找表并外提 `srgb_colour` 分支，同时完成两处零视觉差异的每帧热路径优化（复用 `effect_instances_scratch` 缓冲、阴影未变帧跳过动态投射体收集与 `HashMap` 查找）。2048×2048 sRGB 贴图 mip 链生成由 **210.171 ms** 降至 **21.840 ms**（**9.6×** 提速，纯色彩转换部分约 **22.6×** 提速），非色彩贴图由 **20.150 ms** 降至 **13.425 ms**（**1.5×** 提速）。所有单测、clippy 与 GPU `scene_pixels` 像素测试均通过。

## 1. 改动内容

### 1.1 `crates/demosight-render3d/src/materials.rs`（mipmap 查找表与分支外提）
1. 新增两张静态 `OnceLock` 查找表：
   - `SRGB_TO_LINEAR: OnceLock<[f32; 256]>`：预存 `0..=255` 每个 sRGB 字节对应的精确 IEEE `f32` 线性光值。
   - `LINEAR_TO_SRGB: OnceLock<[u8; 4096]>`：4 KiB 查表覆盖 `[0.0, 1.0]`（可完全驻留 L1 数据缓存），并在暗部线性段（`linear <= 0.0031308`）直接执行精确线性公式 `(linear.max(0.0) * (12.92 * 255.0)).round() as u8`。
2. 将 `srgb_colour` 分支完全外提到级别循环之外，拆分为 `downsample_level_srgb` 与 `downsample_level_linear` 两个专用函数：
   - 偶数内部区域（所有 2 的幂次贴图 100% 像素）使用双行切片直接访问，移除逐像素 `.min(w - 1)` / `.min(h - 1)` 钳制与 `count` 计数器。
   - 奇数及 `1×N` / `N×1` 边界走独立收尾分支，行为与原钳制 2×2 框滤波严格一致。
   - 非色彩贴图路径纯整数 `u32` 计算（`sum >> 2`），零浮点开销。
   - 输出 `Vec` 预分配金字塔层数容量。
3. 新增 3 个单元测试：
   - `srgb_lut_round_trips_every_byte_with_zero_error`：验证 `0..=255` 全部 256 个字节的 `SRGB_TO_LINEAR` 与精确公式位级一致，且往返误差严格为 `0`。
   - `srgb_lut_matches_exact_powf_within_one_lsb_on_2x2_grid`：覆盖全部 `256×256` 双值组合（65,536）及 20 档（含暗部线性段 `0..=12`）四值全组合（160,000），共 **225,536** 组采样与精确 `powf` 对比。
   - `non_colour_mip_chain_matches_reference_for_odd_and_1d_sizes`：验证 `(1,1)`、`(1,5)`、`(5,1)`、`(3,5)`、`(5,3)`、`(4,4)`、`(8,4)` 非色彩贴图与原钳制参考实现逐字节完全一致。

### 1.2 `crates/demosight-render3d/src/lighting.rs` 与 `crates/demosight-render3d/src/lib.rs`（零视觉差异热路径优化）
1. **热路径 1：阴影未脏帧跳过动态投射体收集与 `Vec` 分配**
   - `lighting.rs`：`ShadowDirtyTracker` 与 `SunShadow` 新增只读查询 `needs_update(&self, dynamic_fingerprint: u64) -> bool`，并在 `shadow_dirty_tracker_skips_unchanged_frames` 中断言其与 `begin_frame` 一致。
   - `lib.rs`：`submit_view_range` 改为先计算动态阴影 `fingerprint`，仅在 `self.sun_shadow.needs_update(fingerprint)` 为真时才分配（并按上限 `with_capacity`）`skinned_casters` / `rigid_casters` 与遍历 `agent_models`。暂停或仅移动相机时零堆分配、零 `HashMap` 查找，数学上与原 `SunShadow::update` 早期返回严格等价。
2. **热路径 2：复用 `effect_instances_scratch` 缓冲消除每帧堆分配**
   - `lib.rs`：`Render3d` 新增持久 `effect_instances_scratch: Vec<EffectInstance>` 字段，`upload_effects` 改用 `clear()` + `extend(...)` 复用容量，替代每帧 `collect::<Vec<EffectInstance>>()`。上传字节序列与统计计数逐位一致。

## 2. 验证证据

### 2.1 2048×2048 合成贴图 mip 生成基准（`--release`，预热 1 次后取 10 次均值）

| 模式 | 优化前 | 优化后 | 加速比 |
|---|---|---|---|
| sRGB 色彩贴图（`srgb_colour = true`） | `210.171 ms` | `21.840 ms` | **9.62×**（纯色彩转换 `190.02 ms → 8.42 ms`，约 **22.6×**） |
| 非色彩贴图（`srgb_colour = false`） | `20.150 ms` | `13.425 ms` | **1.50×** |

### 2.2 sRGB LUT 精度验证
- 256 字节往返误差：`0` LSB（`to_linear` 位级精确一致，`to_srgb(to_linear(b)) == b` 全部通过）。
- 2×2 均值网格对比精确 `powf`（`SRGB_LUT_ACCURACY`）：
  - 总样本：`225,536`
  - 精确 0 LSB 一致：`219,468`（**97.31%**）
  - 差异 1 LSB：`6,068`（**2.69%**）
  - 最大差异：`1` LSB（满足 `<= 1` LSB 要求）。

### 2.3 自动检查（隔离 `LOCALAPPDATA` 至 `.demosight-local\worker-data`）
- `cargo fmt --all --check`：通过（exit 0）。
- `cargo clippy -p demosight-render3d --all-targets -- -D warnings`：通过（exit 0）。
- `cargo test -p demosight-render3d`：通过（exit 0），共 **134 通过，0 失败，2 忽略**（较批次 B5 +3 个新增单测）：
  - `lib` 单元测试：**96 通过，0 失败，0 忽略**（0.02s）
  - `tests/a4_gpu.rs`：**6 通过，0 失败，0 忽略**（1.66s）
  - `tests/c1_analysis_acceptance.rs`：**3 通过，0 失败，2 忽略**（323.12s）
  - `tests/scene_pixels.rs`：**29 通过，0 失败，0 忽略**（15.80s）
  - `Doc-tests demosight_render3d`：**0 通过，0 失败，0 忽略**（0.00s）
