# 批次 3：清理不再启动的旧自动分析界面与路由代码（分支 `refactor/remove-legacy-analysis`）

- 日期：2026-12-28
- 版本号：保持 `0.1.0` 不变
- 结论：彻底移除主程序中不再启动的 3 个旧自动分析死模块（共 2,983 行死代码、12 个仅测死代码的单测）并解除 `demosight-app` 对 `demosight-analysis` 的依赖；保留 `crates/demosight-analysis` crate 与 `c1_analysis_acceptance.rs` 不动。全部功能与画面零回归。

## 1. 改动内容

1. **删除 3 个死模块文件**（共 2,983 行）：
   - `crates/demosight-app/src/analysis_ui.rs`（522 行，2 个死代码单测）
   - `crates/demosight-app/src/analysis_data.rs`（1,958 行，8 个死代码单测）
   - `crates/demosight-app/src/analysis_route.rs`（503 行，2 个死代码单测）
2. **`crates/demosight-app/src/lib.rs`**：移除 3 个模块声明。
3. **`crates/demosight-app/src/app.rs`**：移除 98 行死字段/死分支（`BackgroundMsg::AnalysisCatalog` / `RouteDemo`、`DemoSightApp.analysis`、`reset_analysis_for_new_session`、`poll_analysis`、`refresh_analysis_lifecycle`、`heatmap_decals` / `route_lines` 叠加死代码）。
4. **`crates/demosight-app/src/cache_cleanup.rs`**：保留对历史 `.dsanalysis` 旧缓存文件的清理逻辑与全部测试，改用本地常量 `const ANALYSIS_FORMAT_VERSION: u32 = 3;`（注明与 `demosight-analysis/src/cache.rs` 同步）。
5. **`crates/demosight-app/Cargo.toml` & `Cargo.lock`**：移除 `demosight-app` 对 `demosight-analysis` 的依赖。

## 2. 验证证据

### 2.1 全量检查
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1`（隔离数据目录）：
  - 格式：通过，1 秒
  - clippy `-D warnings`：通过，6 秒
  - 测试：通过，330 秒
  - 测试数量：**819 通过，0 失败，13 忽略**（较批次 2 的 831 精确减少 12 个，即随死模块移除的 12 个旧分析单测；其余测试未动）
  - 真实数据文件夹：未变化。

### 2.2 回归离屏截图（`scripts\shots.ps1 -Name b3-cleanup -Only 01,02,06,07,08,09,10,15`）
- `01-first-person-t`：458 FPS（最慢 1% 3.1ms）
- `02-follow-ct`：634 FPS（最慢 1% 2.3ms）
- `06-map`：1,309 FPS（最慢 1% 1.1ms）
- `07-five`：523 FPS（最慢 1% 3.3ms）
- `08-replay`：353 FPS（最慢 1% 3.6ms）
- `09-utility`：1,855 FPS（最慢 1% 0.9ms）
- `10-summary`：1,995 FPS（最慢 1% 0.8ms）
- `15-statistics`：7,354 FPS（最慢 1% 0.4ms）
- 已打开检查 `01-first-person-t.png` 和 `10-summary.png`：画面渲染、准星、地图、总结页所有数字与细节完全正常。
