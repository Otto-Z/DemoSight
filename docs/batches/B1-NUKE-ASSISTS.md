# 批次 1：Nuke 6 个中文点位名与总结页助攻口径修复（分支 `fix/nuke-callouts-and-assists`）

- 日期：2026-12-28
- 版本号：保持 `0.1.0` 不变
- 结论：补齐 Nuke 缺失的 6 个中文点位名，并在 `ReviewMatch::read_kill` 与 `assisted` 中过滤掉自身/攻击者/同队/同阵营助攻；`demo21` 与 CS2 游戏内计分板 `DEMO21_BOARD` 仍完全一致，Nuke 录像 2 原先多算的 1 次队友误伤助攻已修正。

## 1. 改动内容

1. **`crates/demosight-review/src/names.rs`**
   - 在 `place_label` 补齐 Nuke 缺失的 6 个中文名：
     - `Admin` → `管理室`
     - `Vending` → `售货机`
     - `Roof` → `屋顶`
     - `HutRoof` → `小屋顶`
     - `LockerRoom` → `更衣室`
     - `Observation` → `观察室`
   - 在 `places_from_local_demos_have_chinese_names` 测试中增加上述 6 个点位断言。
2. **`crates/demosight-review/src/data.rs`**
   - 保持 CS2 游戏内单助攻口径（不改为 awpy 双助攻，避免破坏 `DEMO21_BOARD`）。
   - 在 `read_kill` 提取 `assister` 时过滤掉：`assister == victim`、`Some(assister) == attacker`、`self.same_team(assister, victim)`，以及事件 `extra` 中 `assister_side` 与 `victim_side` 均非空且相等的情况。
   - 在 `assisted` 中同步检查 `Some(player) != kill.attacker && player != kill.victim && !self.same_team(player, kill.victim)`。
3. **`crates/demosight-review/src/data/tests.rs` & `crates/demosight-review/Cargo.toml`**
   - 增加 dev-dependency `serde_json`。
   - 新增单元测试 `read_kill_filters_invalid_and_same_team_assists`，验证合法对手助攻保留、4 类非法/同队助攻均被过滤。
4. **`crates/demosight-app/examples/demo_check.rs`**
   - `kda_from_rounds` 直接调用 `ReviewMatch::stats(None)`，避免与总结页口径分叉。
   - 输出文案注明：`doc.scoreboard()` 为 awpy 双助攻口径，按回合击杀统计为 CS2 单助攻口径。

## 2. 验证证据

### 2.1 定向检查
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1 -Package demosight-review`：
  - 格式通过（1 秒），clippy `-D warnings` 通过（1 秒），测试通过（3 秒）
  - **25 通过，0 失败，1 忽略**（新增 1 项助攻过滤单测）。

### 2.2 `demo21` 游戏计分板一致性测试（隔离 `LOCALAPPDATA`）
- `DEMOSIGHT_SAMPLE_DEMO=<samples>\demo21.dem cargo test -p demosight-review -- --ignored a_real_match_agrees_with_what_the_game_counted`：
  - **1 通过，0 失败**（118.00s），证明 `DEMO21_BOARD` 与游戏内 `m_iKills`/`m_iDeaths`/`m_iAssists` 完全一致。

### 2.3 两份 Nuke 职业录像 `demo_check`
- 录像 1（`vitality-vs-red-canids-m1-nuke.dem`）：
  - `计分：录像自带 10 人（awpy 双助攻口径），按回合击杀算出 10 人（CS2 单助攻口径），不一致 0 人`
- 录像 2（`natus-vincere-vs-furia-m3-nuke.dem`）：
  - `计分：录像自带 10 人（awpy 双助攻口径），按回合击杀算出 10 人（CS2 单助攻口径），不一致 4 人`
  - 修复前为 5 人不一致（其中 1 人 24/20/5 vs 24/20/4 多算队友误伤助攻）；修复后该人不再不一致，剩余 4 人（13/21/7 vs 8、18/21/4 vs 5、21/18/8 vs 9、19/15/3 vs 4）全部严格为 awpy 闪光双助攻口径差（总结页少 1 次助攻，K/D 全同）。

### 2.4 Nuke 点位 `history_report`
- 录像 1 运行 `history_report` 输出显示：`Nuke 管理室`、`Nuke 屋顶` 等新补中文名均正常输出；
  - 全部 10 人、60 个比率、逐场相加 = 总计、T+CT = 总计、各地图相加 = 总计、重读两遍全部通过（0 问题）。
- 6 个新增点位（`Admin`、`Vending`、`Roof`、`HutRoof`、`LockerRoom`、`Observation`）均已由 `names.rs` 单测覆盖，29 个原始点位全部具备中文名（29/29）。

### 2.5 全量检查
- `powershell -ExecutionPolicy Bypass -File scripts\check.ps1`（隔离数据目录）：
  - 格式：通过，1 秒
  - clippy `-D warnings`：通过，1 秒
  - 测试：通过，406 秒
  - 测试数量：**829 通过，0 失败，13 忽略**（较基线 +1，即新增 `read_kill_filters_invalid_and_same_team_assists`）
  - 真实数据文件夹：未变化。
