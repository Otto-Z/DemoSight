# 播放时观看的选手阵亡后自动切到下一位存活选手

- 分支：`fix/death-auto-switch`，从 `night/v0.02` 的 `8f62c2c` 开出，不掺别的改动。
- 起因：Otto 报告“观看的人死亡不会自动切换到下一个人”。检查确认主画面没有这个逻辑，阵亡后只是把第一人称降级为从阵亡位置后方跟随。

## 改了什么

- 新增 `crates/demosight-app/src/review/auto_switch.rs`：
  - `next_alive_after_death` 按本回合 `ReviewRound.lineup` 的键位顺序找下一位：先找下一个存活队友（到末尾回到开头），没有存活队友才找下一个存活对手；全队都死时返回 `None`。存活状态只来自 `TickStore::player_row` 当前 tick 的 `alive`。
  - `AutoSwitchState` 只记“手动选了一个已死的人”这一状态；看的人活着时清掉它。这样手动点阵亡选手（小地图、底部头像、方向键、数字键、总结页等所有走 `choose_player` 的入口）或拖到他已经阵亡的时刻，会停在原视角，直到下一回合他复活；之后再次阵亡会重新自动切。
  - `OttoApp::update_auto_switch` 只在观看页、回放未进行、播放器在播放、非自由镜头、当前回合已经 live、当前选中的人该 tick 为阵亡且未被钉住时才切换。切换走 `select_player`，主镜头、小地图、HUD、输入面板、五画面都跟着同一个人；并弹出提示“某某已阵亡，自动切到 某某”。
- `crates/demosight-app/src/review/state.rs`：新增 `ReviewUi.auto_switch`；`update_review` 每帧调用；`move_clock`（跳转、拖动、逐帧、前后 5 秒等）与 `choose_player` 结束时按当前 tick 更新钉住状态；`watch_from`（关键时刻、总结页跳转、道具回放）在起播时同样钉住；`start_replay` 清掉钉住，死亡回放期间完全不自动切。
- `docs/release/使用说明.txt`：常用按键下加一行说明。
- 行为边界：只有自然播放跨过阵亡那一刻才切。暂停/逐帧跨过去、自由镜头、五画面里的小窗（仍由原有 `dead_view_behavior` 决定变灰或切击杀者）、死亡回放、其他标签页（进去会暂停）都不触发。没人活着时不切，停在阵亡视角到下一回合复活。

## 验证

- `.\scripts\check.ps1 -Package demosight-app`：格式通过、clippy 通过、测试通过 283（新增 `review::auto_switch::tests` 10 个：选人顺序、跳过阵亡、回绕、对手兜底、无人生还、手动钉住与复活释放、回放重置等）。
- 全量 `.\scripts\check.ps1`：格式通过、clippy 通过、测试通过 796、失败 0、忽略 13。
- 无窗口真实录像探测（临时示例 `death_follow_check`，跑完已删除）：`demo21.dem` 第 13 回合（live 74660），观看的 T 选手在第 75646 tick 阵亡；此前暂停帧选中的是该选手，播放后恰在 75646 tick 自动切到同队存活选手，后续 tick 一直跟着且新选手存活。
  - 同一探测里手动选中已阵亡的该选手再播放，保持到探测结束（未切回）。
  - 暂停后逐帧跨过阵亡 tick，保持原选中。
  - 原始输出见 `.demosight-local/night/death-check-demo21.txt`（未纳入版本控制）。
- 截图对比 `.\scripts\shots.ps1 -Name shots-death-auto -Cache shots-before` 退出码 0，15 张场景图 + 10 张 fix 图；`compare_shots` 与 `night/v0.02` 的 `shots-fixed` 比：15 张里若干有差异（定时截图随播放状态变化，且截图脚本取的是实时 tick），`06-map`、`09-utility`、`11-library`、`14-exported`、`15-statistics` 完全相同；抽看 `03-picture-first-person-t.png` 画面正常、有准星和手部。此对比只作回归参考，不作为逐像素等价证据。

## 没做 / 未验证

- 没有在真实窗口里点鼠标验证；只做了无窗口的 `eframe` 驱动探测与单元测试。
- 没有测无人存活到回合结束再复活的真实录像片段；该分支只由单元测试与代码路径覆盖。
- 没有改变五画面的阵亡行为，也没有把 `dead_view_behavior` 设置暴露到设置界面。
- 没有运行 `scripts/package.ps1` 重新打包。
