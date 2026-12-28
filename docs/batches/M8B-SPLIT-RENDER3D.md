# M8b：拆分 `demosight-render3d/src/lib.rs` 单体文件

日期：2026-12-28
分支：`refactor/split-render3d-monolith`
基线提交：`3130a97ee98126979863088946f5f83827b5aa06`

## 目标

将 `crates/demosight-render3d/src/lib.rs`（原 4,683 行）按职责拆分为内聚子模块，每个文件控制在 1,200 行以内。严格零行为变更纯重构：

- 公开 API、结构体布局、WGSL 着色器源码、渲染通道顺序、逻辑与行为保持不变。
- 从 `lib.rs` 完整重导出全部原有 `pub` 项及兄弟模块依赖的 `pub(crate)` 项，下游 crate 与集成测试无需修改任何导入路径。
- 全部单元测试原样迁移，未删除、未修改任何断言。
- 不修改现有模块文件（`backdrop`、`camera`、`effects`、`flames`、`glb`、`hud`、`lighting`、`materials`、`passes`、`raycast`、`scope`、`skinning`、`sky`、`smoke`、`world`）。

## 拆分前后行数统计

| 文件 | 拆分前 | 拆分后 | 职责 |
|---|---:|---:|---|
| `crates/demosight-render3d/src/lib.rs` | 4,683 | 712 | crate 根模块、模块声明与重导出、`Render3d` 结构体、构造与视口/状态访问器 |
| `crates/demosight-render3d/src/types.rs` | — | 508 | 场景/角色/武器/物件/视角模型/特效/统计/配置/GPU 资源类型，以及 `transform_point`、`transform_dir`、`capsule_mesh`、`arrow_mesh` |
| `crates/demosight-render3d/src/textures.rs` | — | 595 | `PreparedAgentModel`、纹理/采样器/绑定组/渲染目标/视口创建辅助函数、`upload_texture_with_mips` |
| `crates/demosight-render3d/src/pipelines.rs` | — | 740 | 主世界 WGSL `SHADER`、`layer_values`、`PipelineSet`、顶点布局与管线构建 |
| `crates/demosight-render3d/src/scene_upload.rs` | — | 920 | `impl Render3d`：静态场景几何、材质批次、图层、光照贴图/LPV、模型资源上传 |
| `crates/demosight-render3d/src/frame_render.rs` | — | 1,105 | `impl Render3d`：每帧动态上传（角色/武器/物件/手模/特效/火焰/烟雾）、相机 uniform 同步、阴影更新与多视口绘制 |
| `crates/demosight-render3d/src/tests.rs` | — | 202 | 原 `lib.rs` 内的 `#[cfg(test)] mod tests` 全部 13 个单元测试（原样迁移） |
| **合计** | **4,683** | **4,782** | 净增 99 行（仅模块头注释与 `use` 导入） |

## API 兼容性说明

- `lib.rs` 保留原有 `pub mod` 与全部 `pub use`，并通过 `pub use types::{...}`、`pub use textures::{PreparedAgentModel, upload_texture_with_mips}` 完整重导出所有对外公开类型、常量与函数。
- 保留兄弟模块引用的 `pub(crate)` 项：`MaterialAlpha`、`PipelineSet`、`vertex_buffer_layout`、`transform_point`、`transform_dir`。
- 未新增任何 `#[allow(...)]` 抑制警告（`pipelines.rs` 中的 `build_pipeline` / `build_pipeline_from` 原样保留原有 `#[allow(clippy::too_many_arguments)]`）。

## 验收命令与结果

运行环境：Windows PowerShell 5.1，`LOCALAPPDATA` 隔离至工作区 `.demosight-local\worker-data`。

| 命令 | 结果 |
|---|---|
| `cargo fmt --all --check` | 通过（退出码 0，无格式差异） |
| `cargo clippy -p demosight-render3d --all-targets -- -D warnings` | 通过（退出码 0，0 警告，1.03s） |
| `cargo test -p demosight-render3d --no-run` | 通过（退出码 0，40.40s；含 `lib.rs`、`a4_gpu.rs`、`c1_analysis_acceptance.rs`、`scene_pixels.rs` 全部编译通过） |
| `cargo test -p demosight-render3d --lib` | `99 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`（0.02s） |
| `cargo test -p demosight-render3d --test a4_gpu` | `6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`（1.27s） |
| `cargo test -p demosight-render3d --test scene_pixels` | `29 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out`（18.55s） |

测试合计：**134 passed; 0 failed; 0 ignored**。

## 未运行项说明

- `c1_analysis_acceptance.rs` 已通过 `cargo test -p demosight-render3d --no-run` 验证编译无误，按任务要求未执行其长耗时运行（约 320s）。
- 仅运行 `demosight-render3d` 的检查与测试，未运行全工作区 `demosight-app` 编译/测试（范围外）。
