# M7：全 10 场录像体检、600 次跳转压测与异常输入健壮性测试

日期：2026-12-28
分支：`test/full-sample-soak-fuzz`
范围：仅新增单元测试与本报告，未修改任何生产逻辑代码。

---

## 1. 全 10 场录像体检（`demo_check`）

运行命令（隔离 `LOCALAPPDATA` 到 `.demosight-local\worker-data`，`demo_check` 自身禁用 `.dscache` 并将地图缓存写入 `.demosight-local/night/map-cache`）：

```powershell
$env:LOCALAPPDATA = (Join-Path (Get-Location).Path '.demosight-local\worker-data')
$demos = Get-ChildItem "$env:USERPROFILE\OttoSamples\*.dem" | Sort-Object Name | ForEach-Object { $_.FullName }
cargo run --release -p demosight-app --example demo_check -- @demos
```

结果摘要（不输出选手名称与 SteamID）：

| 录像 | 地图 | 回合 | 选手 | 总 tick | 载入(s) | 采样数 | 非有限位置/视角 | 站地差距(中位数 / 95% / >8 占比 / 落空) | 掉枪差距(停稳数 / 中位数 / 95% / >8 占比 / 落空) | 计分不一致 | 回合异常(始>=终/断号/无胜方) |
|---|---|---:|---:|---:|---:|---:|---:|---|---|---:|---:|
| `demo09.dem` | `de_dust2` | 24 | 10 | 157415 | 5.8 | 17591 | 0 / 0 | -0.72 / [-10.16, -0.03] / 4.23% (700) / 11 | 456 / -1.20 / [-58.56, +2.83] / 7.24% (33) / 0 | 2 | 0 / 0 / 0 |
| `demo11.dem` | `de_mirage` | 22 | 10 | 147021 | 6.2 | 17410 | 0 / 0 | -0.48 / [-12.62, -0.03] / 4.75% (784) / 0 | 393 / -1.19 / [-59.53, +2.19] / 7.38% (29) / 0 | 4 | 0 / 0 / 0 |
| `demo12.dem` | `de_anubis` | 15 | 10 | 86592 | 5.4 | 10054 | 0 / 0 | -0.03 / [-12.81, -0.03] / 17.20% (1662) / 0 | 284 / -1.09 / [-58.19, +3.54] / 7.75% (22) / 0 | 0 | 0 / 0 / 0 |
| `demo13.dem` | `de_inferno` | 19 | 10 | 128175 | 8.1 | 14381 | 0 / 0 | -0.16 / [-10.59, -0.03] / 4.75% (653) / 0 | 340 / -1.19 / [-53.12, +2.93] / 6.76% (23) / 0 | 2 | 0 / 0 / 0 |
| `demo15.dem` | `de_anubis` | 20 | 10 | 121744 | 4.9 | 14733 | 0 / 0 | -0.03 / [-11.37, -0.03] / 14.63% (2078) / 0 | 344 / -1.06 / [-55.53, +3.75] / 5.23% (18) / 0 | 2 | 0 / 0 / 0 |
| `demo17.dem` | `de_dust2` | 24 | 10 | 155237 | 6.6 | 17084 | 0 / 0 | -0.72 / [-9.88, -0.03] / 3.71% (598) / 6 | 492 / -1.22 / [-55.21, +1.97] / 9.55% (47) / 0 | 3 | 0 / 0 / 0 |
| `demo18.dem` | `de_anubis` | 24 | 10 | 165844 | 7.0 | 18795 | 0 / 0 | -0.03 / [-15.12, -0.03] / 15.03% (2716) / 0 | 443 / -1.00 / [-62.16, +6.89] / 9.48% (42) / 0 | 0 | 0 / 0 / 0 |
| `demo21.dem` | `de_mirage` | 24 | 10 | 145948 | 5.2 | 17681 | 0 / 0 | -0.48 / [-12.84, -0.03] / 5.49% (918) / 8 | 414 / -1.09 / [-64.49, +1.56] / 7.73% (32) / 0 | 2 | 0 / 0 / 0 |
| `natus-vincere-vs-furia-m3-nuke.dem` | `de_nuke` | 29 | 11 | 262968 | 12.7 | 32853 | 0 / 0 | -0.03 / [-10.70, -0.03] / 7.84% (2461) / 49 | 757 / -1.31 / [-72.66, -0.66] / 18.15% (137) / 2 | 4 | 0 / 0 / 0 |
| `vitality-vs-red-canids-m1-nuke.dem` | `de_nuke` | 17 | 10 | 165297 | 10.2 | 21602 | 0 / 0 | -0.03 / [-8.63, -0.03] / 7.32% (1519) / 50 | 422 / -1.31 / [-71.41, -0.62] / 17.77% (75) / 0 | 0 | 0 / 0 / 0 |

合计：
- **10/10** 场全部正常载入，无崩溃或报错。
- 总回合 **218**，总 tick **1,536,241**，每 64 tick 采样存活选手 **182,184** 个样本。
- 非有限位置 / 视角：**0 / 0**。
- 回合异常（开始 >= 结束 / 编号不连续 / 胜方为空或未知）：**0 / 0 / 0**。
- 站地高度差中位数位于 **[-0.72, -0.03]**；掉枪高度差中位数位于 **[-1.31, -1.00]**。
- 计分差异明细（按匿名序号；录像自带为 awpy 双助攻口径，程序按回合击杀使用 CS2 单助攻口径）：
  - `demo09.dem`（2 人）：第 1 人 `30/12/5` vs `30/12/6`；第 6 人 `15/19/4` vs `15/19/5`
  - `demo11.dem`（4 人）：第 1 人 `18/19/5` vs `18/19/6`；第 3 人 `17/11/2` vs `17/12/2`；第 7 人 `27/14/8` vs `27/14/9`；第 8 人 `10/13/7` vs `10/14/8`
  - `demo13.dem`（2 人）：第 2 人 `15/13/2` vs `15/14/2`；第 10 人 `8/15/1` vs `8/15/2`
  - `demo15.dem`（2 人）：第 8 人 `24/13/5` vs `24/14/5`；第 9 人 `17/15/4` vs `17/15/5`
  - `demo17.dem`（3 人）：第 6 人 `14/18/9` vs `14/18/10`；第 7 人 `11/19/6` vs `11/19/7`；第 9 人 `20/17/5` vs `20/18/5`
  - `demo21.dem`（2 人）：第 9 人 `13/16/4` vs `13/17/4`；第 10 人 `13/16/4` vs `13/17/5`
  - `natus-vincere-vs-furia-m3-nuke.dem`（4 人）：第 2 人 `13/21/7` vs `13/21/8`；第 5 人 `18/21/4` vs `18/21/5`；第 6 人 `21/18/8` vs `21/18/9`；第 7 人 `19/15/3` vs `19/15/4`
  - 注：部分场次中录像自带 `D` 比按回合击杀多 1（如 `demo11`/`demo13`/`demo15`/`demo17`/`demo21`），`A` 差异为 1（awpy 双助攻 vs CS2 单助攻口径）。

注：`demo_check` 在 PowerShell 下使用 `2>&1 | Tee-Object` 时因 `cargo` 进度输出到 stderr 被 PS 5.1 包装为 `NativeCommandError` 而使脚本返回码显示 1，10 场录像本身全部正常输出且无错误行。

---

## 2. 600 次跳转压测（`soak` on `demo21.dem`）

运行命令（`soak.rs` 内部将应用数据目录指向 `.demosight-local/night/soak-data`，同时隔离 `LOCALAPPDATA` 到 `.demosight-local\worker-data`）：

```powershell
$env:LOCALAPPDATA = (Join-Path (Get-Location).Path '.demosight-local\worker-data')
$demo21 = Join-Path $env:USERPROFILE 'OttoSamples\demo21.dem'
cargo run --release -p demosight-app --example soak -- $demo21 600
```

- 载入完成：20,875 帧，**16.8 秒**
- 总跳转：**600 次**（每 50 次轮换视角：第一人称 / 跟随 / 五视角 / 死亡回放）
- 总绘制（载入后）：**13,200 帧**
- 总墙钟耗时：**132.65 秒**（含 release 编译 55.59 秒，运行阶段约 77 秒）
- 退出码：**0**，无 panic、无异常中断

内存与帧耗时明细：

| 跳转序号 | 工作集内存 (MB) | 该 50 次平均帧时间 (ms) | 最慢一帧 (ms) | 累计绘制帧数 |
|---:|---:|---:|---:|---:|
| 50 | 1082.1 | 3.07 | 4.70 | 1100 |
| 100 | 1097.9 | 8.86 | 19.03 | 2200 |
| 150 | 1181.2 | 14.16 | 38.87 | 3300 |
| 200 | 1229.4 | 2.31 | 2.47 | 4400 |
| 250 | 1232.1 | 1.86 | 1.95 | 5500 |
| 300 | 1230.2 | 2.15 | 2.32 | 6600 |
| 350 | 1228.7 | 2.27 | 4.94 | 7700 |
| 400 | 1228.8 | 3.12 | 4.18 | 8800 |
| 450 | 1228.8 | 2.04 | 2.74 | 9900 |
| 500 | 1228.8 | 2.96 | 3.11 | 11000 |
| 550 | 1228.8 | 4.68 | 10.78 | 12100 |
| 600 | 1228.8 | 2.21 | 2.45 | 13200 |

内存结论：首次进入五视角（101–150）与死亡回放（151–200）后工作集从 **1082.1 MB** 上升至峰值 **1232.1 MB**（第 250 次），随后在第 350–600 次稳定在 **1228.7–1228.8 MB**（第 400–600 次连续 200 次跳转无增长），未观察到持续泄漏。

---

## 3. 异常 / 截断输入健壮性单元测试

新增测试（全部断言返回 `Err` 且零 panic，未改动生产代码）：

1. **`crates/demosight-demo/src/tests.rs`**
   - `dscache_rejects_bad_magic_truncated_header_wrong_version_and_corrupt_payload`：覆盖截断头部（0 / 4 / 8 / `header_len - 1` / `header_len`）、错误魔数、错误格式版本（`0` / `v-1` / `v+1`）、超限声明长度（`MAX_PAYLOAD_BYTES + 1`）、损坏 zstd 载荷及校验和不一致；并验证 `cache::load_cache` 返回 `CacheLoad::CorruptRebuilt` 且自动删除损坏缓存文件。
   - `nonexistent_demo_path_with_cache_options_returns_io_error`：带缓存配置打开不存在的 `.dem` 返回 `DemoError::Io`。
2. **`crates/demosight-clip/src/plan.rs` & `crates/demosight-clip/src/video.rs`**
   - `malformed_plan_inputs_return_invalid_plan_err`：覆盖空片段列表、`end == start`、`end < start`、`NaN`/`+inf`/`-inf` tick、0/负/`NaN`/`+inf`/`-inf` tick 率、fps `0`/`241`/`u32::MAX`、0/负/越界/`NaN`/`+inf` 速度及有限大跨度溢出。
   - `invalid_video_dimensions_and_fps_return_invalid_plan_err`：覆盖宽/高为 0、奇数宽高、低于最小 16、高于最大 4096 及非法 fps（0/241/`u32::MAX`），验证 `VideoSettings::check`、`VideoEncoder::new`、`ClipWriter::new` 均返回 `Err`。
3. **`crates/demosight-assets/src/map_cache.rs`**
   - `malformed_headers_versions_truncations_and_corrupt_indices_return_err`：覆盖错误魔数、多点截断（0 / 4 / 8 / 15 / 16 / `payload_start - 1` / `payload_start`）、固定头格式版本不匹配（`0` / `v-1` / `v+1`）、非法头部长度（`0` / `MAX_HEADER_BYTES + 1` / `u32::MAX`）、损坏 JSON 头、越界网格顶点索引、越界碰撞三角形索引、越界碰撞属性索引及损坏 zstd 载荷。

---

## 4. 代码审查备注（未改动生产代码）

- 在 `crates/demosight-clip/src/plan.rs` 的 `ClipPlan::new` 中，循环内 `first_frames.push(next.max(previous + 1))` 在出现多段且前一段 `(seconds * fps).round() as usize` 饱和至 `usize::MAX` 时，下一段 debug 构建下会触发 `previous + 1` 整数溢出 panic（需超大 `end_tick` 如 `1e20`）。本次任务限定仅新增测试，不改生产代码，记录供后续单独修复（改用 `previous.saturating_add(1)` 或在循环内提前检查 `seconds > MAX_CLIP_SECONDS`）。

---

## 5. 自检结果

隔离 `LOCALAPPDATA` 到 `.demosight-local\worker-data` 后依次执行，全部退出码 0：

| 命令 | 结果 |
|---|---|
| `cargo fmt --all --check` | 通过（`FMT_OK`） |
| `cargo clippy -p demosight-demo -p demosight-clip -p demosight-assets --all-targets -- -D warnings` | 通过（`CLIPPY_OK`，0 warning） |
| `cargo test -p demosight-demo -p demosight-clip -p demosight-assets` | 通过（`TEST_OK`） |

单元测试明细：

- `demosight-assets`：`108 passed; 0 failed; 7 ignored`（2.38s）
- `demosight-clip`：`24 passed; 0 failed; 0 ignored`（3.94s）
- `demosight-demo`：`47 passed; 0 failed; 2 ignored`（104.81s，含真实录像 `demo21.dem` 装备值核对测试）
- doc-tests（上述 3 个 crate）：各 `0 passed; 0 failed; 0 ignored`

未验证项：
- 本次未跑全工作区 `cargo test --workspace` 与窗口交互/渲染截图（不在 M7 范围）。
- `demo_check` 仅打印匿名序号统计，未人工逐回合核对 `demo11`/`demo13`/`demo15`/`demo17`/`demo21` 中录像自带 `D` 多 1 的具体事件原因。
