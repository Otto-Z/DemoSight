# DemoSight v0.1.0 合并、全项目改名与公开发布验收记录

- 日期：2026-12-25
- 结论：已完成全部最新分支合并、全项目改名为 **DemoSight v0.1.0**、公开前隐私脱敏与冗余清理，并通过全量格式、`clippy -D warnings`、工作区测试、`heatel` 测试与 Release 编译验收。

## 1. 合并的最新进展

在 `night/v0.02` + `summary-flash-teammates`（队友闪光列）+ `review/today-cleanup`（今日代码整理加固）的基础上，整合了以下分支：

- `fix/sniper-scope-crosshair`（大狙一镜/二镜镜筒与 2px 十字线、AUG/SG 553 镜内点、CS2 整像素准星重写、导出与主界面共用绘制）
- `fix/death-auto-switch`（播放期间观看的选手阵亡后自动切到下一位存活队友/对手）
- `verify/nuke-demo`（Nuke 双层职业比赛录像验证与多层雷达按实体边缘拟合修复）

## 2. 全项目改名（Otto Demo CS2 -> DemoSight）

- **15 个 workspace crate**：`crates/otto-*` → `crates/demosight-*`，`Cargo.toml` 版本升至 `0.1.0`。
- **程序与核心类型**：主程序 `otto-demo-cs2` → `demosight`（窗口标题 `DemoSight v0.1.0`），裁剪 CLI `otto-clip` → `demosight-clip`，`OttoApp` → `DemoSightApp`。
- **用户数据目录与安全迁移**：`%LOCALAPPDATA%\DemoSight\`；首次启动检测到旧版 `%LOCALAPPDATA%\OttoDemoCs2\` 时，只复制用户设置（不含 `demo-library-cache.json`）、`notes/` 和 `history/`，不搬运大缓存与日志，不删除旧目录（已添加单元测试覆盖）。
- **环境变量与缓存格式**：全面切换为 `DEMOSIGHT_*` 并保留 `OTTO_*` 向后兼容回退；缓存魔数/扩展名切换为 `DSCACH01`（`.dscache`）、`DSANALY2`（`.dsanalysis`）、`DSMAP001`。
- **脚本与文档**：更新 `README.md`、`AGENTS.md`、`docs/HANDOFF.md`、`docs/release/使用说明.txt` 及全部 4 个 PowerShell 脚本（`check.ps1`、`package.ps1`、`shots.ps1`、`switch-matrix.ps1`），均保留 UTF-8 BOM 并通过 Windows PowerShell 5.1 解析检查（0 错误）。

## 3. 验收结果

### 3.1 全量检查（`scripts\check.ps1`，隔离数据目录）

- 格式（`cargo fmt --all --check`）：通过，1 秒
- 静态检查（`cargo clippy --workspace --all-targets --locked -- -D warnings`）：通过，9 秒
- 测试（`cargo test --workspace --locked --no-fail-fast`）：通过，436 秒
- 测试数量：**828 通过，0 失败，13 忽略**
- 真实数据文件夹（`%LOCALAPPDATA%\DemoSight` 与 `%LOCALAPPDATA%\OttoDemoCs2`）：未变化

### 3.2 `vendor/heatel` 测试

`cargo test --manifest-path vendor/heatel/Cargo.toml --target-dir target/heatel --lib --test hostile --test vtex`：

- `lib`：103 通过，0 失败，0 忽略（1.03s）
- `hostile`：41 通过，0 失败，0 忽略（0.88s）
- `vtex`：16 通过，0 失败，0 忽略（1.44s）

### 3.3 Release 编译

`cargo build -p demosight-app --bin demosight --release --locked`：

- 成功（17.82s），产物 `target\release\demosight.exe`（31,594,496 字节）

### 3.4 公开前隐私与冗余审计

- 已移除含真实 SteamID 与本机路径的 `docs/batches/*-evidence/` 与 `docs/batches/goldens/`（并加入 `.gitignore`），清理过时 pre-v0.02 原始批次记录。
- 剩余文档中的所有选手昵称与本机路径已脱敏。
- 审计命令结果：
  - `git grep -i "ottoz"`：**0 处**
  - `git grep -E "7656119[0-9]{10}" -- docs/`：**0 处**（仅 `crates/` 单元测试内保留合成测试 ID）
  - 选手昵称扫描：**0 处**
  - `git ls-files "*.dem" "*.vpk" "*.vmdl_c" "*.vtex_c"`：**0 个**
- 以单次干净 orphan 提交重置公开仓库历史，清除全部过期本地分支、旧标签与失效 worktree。

## 4. 未验证 / 说明

- 本次改名未重新开启 GUI 窗口进行人工鼠标操作验证（渲染与界面逻辑未做行为变更，仅做名称与迁移逻辑更新；迁移逻辑与全部功能已有单元测试覆盖）。
- 13 项忽略测试需要本机外部录像样本环境变量，未在本次运行。
