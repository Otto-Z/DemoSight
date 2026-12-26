# DemoSight v0.1.0

独立的 CS2 比赛录像（`.dem`）2D / 3D 观看与赛后复盘播放器，全部用 Rust 编写（Windows）。

无需启动 CS2，即可流畅观看并复盘比赛录像：

- **多种观看视角**：第一人称、跟随、自由视角、大地图、五画面同屏；支持全屏（`F11`）。
- **还原赛场画面**：地图自带光照、人物/武器阴影、梯度雾、烟雾、火焰、弹痕、手雷轨迹与掉落武器均按录像数据绘制。
- **开镜与整像素准星**：狙击枪（AWP / SSG 08 / SCAR-20 / G3SG1）一镜/二镜镜筒与十字线；AUG / SG 553 镜内红点；未开镜准星按 CS2 整像素规则渲染。
- **高效复盘工具**：回合与关键时刻跳转、快速切换选手、观看选手阵亡后自动切到下一位存活选手、双画面死亡回放、道具复盘、每局总结（含买枪经济与闪到队友统计）、比赛笔记与跨场统计。
- **视频导出**：内置纯 Rust H.264 / AAC / MP4 导出 1080p 片段。
- **多楼层地图**：支持 Nuke 等多层雷达图独立贴合。

## 编译与打包

需要 Windows 10/11、Rust MSVC 工具链（版本由 `rust-toolchain.toml` 固定）。

```powershell
# 运行全量检查（格式、clippy、测试，自动隔离测试数据目录）
powershell -ExecutionPolicy Bypass -File scripts\check.ps1

# 编译并运行
cargo run -p demosight-app --release --bin demosight

# 打包发布压缩包：dist\demosight-v0.1.0.zip
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

## 文档

- 使用者说明：[docs/release/使用说明.txt](docs/release/使用说明.txt)
- 开发交接：[docs/HANDOFF.md](docs/HANDOFF.md)（项目规则见 [AGENTS.md](AGENTS.md)）
- 分析指标定义：[docs/metrics.md](docs/metrics.md)
- 快捷键说明：[docs/shortcuts.md](docs/shortcuts.md)

## 边界与隐私

- **只读 CS2 安装目录**：不注入、不读写 CS2 进程、不改安全软件设置、不联网。
- **本地数据目录**：设置、缓存、日志、笔记与历史记录仅写入 `%LOCALAPPDATA%\DemoSight\`（首次启动如检测到旧版 `%LOCALAPPDATA%\OttoDemoCs2\`，会仅复制设置/笔记/历史，不删旧目录）。
- **无版权资源**：仓库和安装包不包含任何 Valve 游戏资源或比赛录像。

## 许可

本项目代码采用 MIT 协议（[LICENSE](LICENSE)）。第三方依赖许可详见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)；`vendor/heatel` 采用 MIT 协议并保留原始许可。
