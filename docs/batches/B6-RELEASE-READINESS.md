# 批次 6：发布前就绪收尾与总验收（分支 `chore/release-readiness`）

- 日期：2026-12-28
- 版本号：严格保持 `0.1.0` 不变
- 结论：新增一键复制脱敏诊断摘要与打开日志文件夹入口；核对 Windows 运行时第三方依赖（283/283 全部收录在 `THIRD-PARTY-NOTICES.md`）、`vendor/heatel` 4 个补丁与 160 项测试全部通过；更新 `HANDOFF.md` 与 `使用说明.txt`（保持 UTF-8 BOM 与 `v0.1.0`）。

## 1. 改动内容

1. **`crates/demosight-platform/src/dialogs.rs`**
   - 新增 `open_folder(path: &Path) -> std::io::Result<()>`（Windows 下校验目录存在后用 `explorer.exe` 打开）。
2. **`crates/demosight-app/src/review/options.rs`**
   - 新增脱敏纯函数 `diagnostic_summary(...) -> String`（含版本、系统/架构、显卡名、图形后端、驱动、当前地图名与关键画面开关，剔除 `\`、`/`、`:`，不含任何路径、用户名、SteamID、选手名或录像文件名）。
   - 在「设置 → 文件夹」新增两行：`复制` / `反馈诊断信息`、`打开` / `日志文件夹`。
   - 新增单测 `diagnostic_summary_contains_basics_and_strips_paths`。
3. **`docs/HANDOFF.md` & `docs/release/使用说明.txt`**
   - 补齐 `B1`–`B6` 记录表、更新代码地图与后续待办（保留非 FACEIT 官匹录像、AMD/Intel 显卡与双显示器实测、真实窗口鼠标交互清单、倒地穿墙/侧跑滑步、Windows 代码签名）。
   - `使用说明.txt` 补充新能力说明，保留 UTF-8 BOM（`239,187,191`）与 `DemoSight v0.1.0`。

## 2. 验证证据

### 2.1 定向检查
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1 -Package demosight-app`：
  - 格式通过（1 秒），clippy `-D warnings` 通过（4 秒），测试通过（16 秒）
  - **289 通过，0 失败，0 忽略**（含 `diagnostic_summary` 脱敏单测与 `theme.rs` 内置字体字形覆盖测试）。

### 2.2 第三方许可与 `vendor/heatel` 校验
- `cargo tree -p demosight-app --edges normal --target x86_64-pc-windows-msvc --prefix none --format "{p}"` 对照 `THIRD-PARTY-NOTICES.md`：
  - Windows 运行时外部依赖共 **283** 个，**缺失 0 个**。
- `patches/heatel-*.patch` 反向校验（`git apply --reverse --check`）：
  - `heatel-vtex-compressed-mips.patch`：exit 0
  - `heatel-vbib-cs2-vertex-formats.patch`：exit 0
  - `heatel-material-orm-fallback.patch`：exit 0
  - `heatel-world-normal-fallback.patch`：exit 0
- `vendor/heatel` 测试：
  - `lib`：**103 通过，0 失败**（1.02s）
  - `hostile`：**41 通过，0 失败**（0.90s）
  - `vtex`：**16 通过，0 失败**（1.44s）

### 2.3 全量检查（合入 `main` 前）
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1`（隔离数据目录）：
  - 格式：通过，1 秒
  - clippy `-D warnings`：通过，6 秒
  - 测试：通过，333 秒
  - 测试数量：**822 通过，0 失败，13 忽略**（较批次 5 +1，即新增 `diagnostic_summary_contains_basics_and_strips_paths`）
  - 真实数据文件夹：未变化。

### 2.4 `main` 最终总验收
- 待合入 `main` 后运行 `shots.ps1 -Name b6-final`、`package.ps1` 与隐私/洁净审计补记。
