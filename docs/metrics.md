# Otto-Demo-CS2 分析指标口径（C1）

本文件是 `demosight-analysis` 的指标契约。业务代码必须实现这里写明的公式、单位、阈值、数据来源和局限；实现与文档不一致时，以重新评审后的文档为准，并递增 `ANALYSIS_FORMAT_VERSION`。

## 0. 通用约定

- **坐标**：Hammer world units，Z-up。只使用 `demosight-domain` 的 `WorldPoint`、`ViewAngles`、`horizontal_speed`、`tick_to_seconds`、`seconds_to_tick`、`WorldPoint::distance` 和 `demosight_domain::raycast`；分析库不做渲染坐标换算。
- **时间**：tick 是唯一时间真相；秒/毫秒只由 `TickStore.tick_rate` 换算。`reaction_ms = (tick1 - tick0) * 1000 / tick_rate`；窗口 tick 数 `round(seconds * tick_rate)`。
- **玩家数据**：位置、眼位、眼高、视角、后坐力、存活、队伍、速度、闪光、血量、护甲全部只从 `TickStore` 读取。事件只来自 `DemoDocument` 已去重的 `shots()`、`damages()`、`kills()`、`blinds()`、`smokes()`、`fires()`。
- **raw 与 derived**：事件原始字段原值保留；由 tick/位置/角度等派生的字段另存，并带 `source_event_index`、`tick`/`start_tick`/`end_tick`、`round`、`quality`、`source`。
- **缺失与非有限值**：NaN/inf/缺列/无碰撞网格不补 0、不猜“安全”；写 `None`/`Unknown` 并记 `AnalysisDiagnostic`。
- **可见性基础**：只对同 tick 双方都 `alive == true`、位置有效、`Team` 明确且互为敌对的**有序对**计算。从观察者眼睛位置向对方头部锚点和胸部锚点各发一条射线。头部锚点 = `pos + z * (eye_height * 0.94)`，胸部锚点 = `pos + z * (eye_height * 0.72)`；眼高非有限或不在 `(0, 200]` Hammer units 时回退 64 并记诊断。锚点是语义近似，不是骨骼或角色碰撞体。
- **射线遮挡**：墙命中距离 `< target_distance - 1e-4` 才算先挡；否则射线直达目标。烟用中心 `SmokeRecord.position`、半径 `140` Hammer units 的**球体近似**；只有球体进入距离 `< min(wall_hit, target_distance) - 1e-4` 才算烟先挡。任一锚点畅通记 `Visible`；无墙且无畅通线、至少一条目标线被烟挡记 `SmokeBlocked`；无碰撞网格、缺位置或非有限值记 `Unknown`（不当作 blocked）。`visible_bits` = 头或胸任一无遮挡。
- **看得到（seen）**：`visible_bits` 只说明两人之间没有遮挡，不看朝向。准星放置、反应时间、对枪胜负原因用的是“看得到”：无遮挡，并且对方头部或胸部锚点在观察者的画面里。画面按 `TickStore.fov`（缺失按 90°，4:3 基准）换算到 16:9，即不开镜时水平约 106°、垂直约 74°。demo 不记录玩家的分辨率，用 4:3 的玩家实际看到的更窄。这不代表玩家真的注意到了对方。
- **质量标签**：`ExactRaw`（直接保留原始值）、`Derived`（确定性换算）、`AnchorApprox`（人体锚点近似）、`SphereApprox`（烟雾球体近似）、`Estimated`（缺墙点/端点回退）、`ReferenceApprox`（外部教学弹道参考）、`Unknown`。近似值不得称为精确值。

### 0.1 全局阈值（`AnalysisConfig` 默认值）

| 配置 | 默认值 | 单位 | 性质与来源 |
| --- | --- | --- | --- |
| `IDLE_WINDOW_SECONDS` | 3.0 | s | 计划书交火结束规则；`idle_ticks = round(3.0 * tick_rate)` |
| `SPRAY_BURST_GAP_TICKS` | 16 | tick | 工程阈值：同回合同人同武器相邻枪间隔不超过它归为同一连射 |
| `SMOKE_RADIUS_HAMMER_UNITS` | 140.0 | Hammer units | 烟雾球体近似半径，不是真实烟雾体积 |
| `HEAD_ANCHOR_FRACTION` | 0.94 | 比例 | 沿用 B4 语义锚点，乘眼高得头部锚点 |
| `CHEST_ANCHOR_FRACTION` | 0.72 | 比例 | 沿用 B4 语义锚点，乘眼高得胸部锚点 |
| `CROSSHAIR_ADVANTAGE_EDGE_DEGREES` | 5.0 | 度 | 工程启发式：角度优势达到 5° 才作为胜负原因 |
| `MOVEMENT_GRID_HAMMER_UNITS` | 256.0 | Hammer units | XY 聚合网格边长，仅聚合不是地图区域 |
| `TRADE_WINDOW_SECONDS` | 5.25 | s | awpy 3.7.0 `TRADE_SECONDS`；`trade_ticks = round(5.25 * tick_rate)` |
| `ACCURATE_SPEED_FRACTION` | 0.34 | 比例 | 社区/Leetify 风格急停口径，非 Valve 官方；`limit = 0.34 * max_speed` |
| `EYE_HEIGHT_FALLBACK` | 64.0 | Hammer units | TickStore 缺有效眼高时的显式回退 |

## 1. 准星放置

- **定义/公式**：每个存活敌对有序对从“看不到”变为“看得到”（见第 0 节）的 tick（可见 episode onset），取观察者眼位 `eye = pos + z * eye_height` 与目标头部锚点 `head_anchor = target_pos + z * (target_eye_height * 0.94)`。主角度 `angle_deg = atan2(‖cross(â, t̂)‖, clamp(dot(â, t̂), -1, 1)) * 180 / pi`（等价于 `acos(clamp(dot(â, t̂), -1, 1))`，用 atan2 避免近 0° 的 acos 精度损失），其中 `aim = view.with_punch(punch).forward()`；同时保存原始视角 `view.forward()` 算出的 `angle_raw_deg`、`aim`/目标方向向量、观察者 eye、目标 head anchor、tick、round、observer/target、source。
- **单位**：度（degree）；向量为归一化无量纲。
- **阈值/触发**：没有“合格”阈值，结果连续输出。首个 tick 就可见的 episode 将 `first_observed` 标为 `true`（不是从 blocked 转变，不能伪称首次发现优势）；`Unknown` 不视为 blocked。
- **数据来源**：`TickStore::player_row` 的 `pos/eye_height/eye/alive/team/punch`；`VisibilityTimeline`；`demosight_domain::ViewAngles::{forward, with_punch}` 与 domain 角度函数。
- **已知局限**：头部/眼睛是语义锚点近似，不含骨骼、角色姿态、动画或真实碰撞体表面；`with_punch` 是后坐力修正口径，因此同时给 raw 值与修正值，展示/报告必须注明用了哪一列。缺位置/眼高/非有限角度输出 `None` 并记诊断，不输出伪 0 度。

## 2. 反应时间

- **定义/公式**：对每个可见 episode（onset tick 起，同一 observer 对同一 target 连续可见且两者存活），找同一 observer 在 `shot_tick >= onset_tick`、仍可见且未死亡前（`<= episode_end_tick`）首个可归因的 `weapon_fire`。`reaction_ms = (shot_tick - onset_tick) * 1000 / tick_rate`。同 tick 开火为 `0.0 ms`；episode 内无枪击为 `None`。
- **归因**：`shots()` 无目标字段时，该 shooter 在可见 episode 中对每个当时可见敌人各生成候选，`candidate_target_count` 记录当时可见敌人数、`ambiguous = candidate_target_count > 1`；`source_event_index` 指向原 shot。非枪械武器（刀、C4、道具）不计入反应枪，但保留原始 weapon 诊断。
- **单位**：毫秒（ms）。
- **阈值**：无固定“反应合格线”；`0 ms` 是“发现同 tick 即开火”的确定值，只由 tick 差推导。多目标归因是歧义近似，不声称玩家意图。
- **数据来源**：`VisibilityTimeline`、`shots()`、`TickStore`（tick_rate/alive/队伍）。
- **已知局限**：demo 没有玩家意图与输入延迟；无目标 shot 在多敌人可见时不能唯一归因。玩家早已面向/预瞄入口时，“可见 onset”不等于认知反应起点；只看得到可见窗口内的首枪，不推断看不见的动机。

## 3. 急停

- **定义/公式**：每个 `shots()` 枪械事件，在开火 tick 从 TickStore 读 shooter 速度，`speed = demosight_domain::horizontal_speed(vel)`（XY 平面，Z 忽略）。武器最大精准速度由注入的 `WeaponLimitProvider::lookup(weapon, scoped)` 给出，`limit = ACCURATE_SPEED_FRACTION * max_speed = 0.34 * max_speed`。`delta = speed - limit`；`over_limit = speed > limit` 只在 `limit` 有限且已知时计算。
- **单位**：`speed`、`limit`、`delta` 为 Hammer units / second（HU/s）。
- **阈值**：精准速度比例 `0.34`，`speed <= limit` 视为急停达标，`speed > limit` 为未达标。`0.34` 是社区/Leetify 风格经验口径，不是 Valve 官方判定。未知武器、未知 scoped 状态或非法上限输出 `limit_known=false`、`over_limit=None`，绝不把未知当安全。比较用未舍入 f32，展示再舍入。
- **数据来源**：`TickStore::player_row` 的 `vel`、`weapon_id`、`is_scoped` 及 `TickStore::weapon_names`（仅缺武器回退）；`shots()` 的 weapon/scoped 原始字段；调用方注入的武器表（B2 表或显式测试表）。
- **已知局限**：`TickStore.velocity_storage == DerivedFromPosition` 表明速度由位置差分，不是原始网络速度，记录并在结果诊断；`weapon_fire` 缺失武器时回退 TickStore 当前武器并标诊断；TickStore 速度与真实服务器瞬时速度可能存在 tick 对齐差；0.34 比例不是官方反作弊/精准度公式。

## 4. 压枪

- **定义/公式**：同回合、同 shooter、同 weapon 的枪械 shot 按 tick 排序，相邻间隔 `<= SPRAY_BURST_GAP_TICKS (16)` 归为一次 burst。以 burst 首枪落点 `p0` 和首枪视角 `ViewAngles.basis()` 的 `right/up` 为局部基，`offset_i = [(p_i - p0) · right, (p_i - p0) · up]`（首枪约定为 `[0, 0]`）。若注入 `SprayReference`，`delta_i = offset_i - reference_i`，并输出 `max_abs_delta`、`mean_abs_delta`；未注入时只输出实际偏移，不生成参考差。
- **落点来源优先级**：同 tick 可匹配的 `damages()` 受伤锚点（`AnchorApprox`）> 沿该发子弹方向 raycast 最近墙点（`Derived`）> 从眼睛到有限端点/最大射程的端点（`Estimated`，需诊断）。每发都从开那一枪时的眼睛位置出发；方向优先用 demo 的 `GE_FireBullets` 记录（`shots().extra` 的 `bullet_pitch` / `bullet_yaw`，已含后坐力，不含随机散布），没有时用当时的视角加 punch。命中时取子弹方向上与受害者等距的点，不用受害者脚下的坐标。参考弹道若为 B4 AK/M4 教学表则标 `ReferenceApprox`，不是 demo 精确弹道。
- **单位**：偏移与 delta 为 Hammer units；间隔为 tick。
- **阈值**：连射分段阈值 16 ticks；参考差只报告数值，不设“压枪合格线”。同一发匹配多命中/多墙点时选最近且最低 `source_event_index` 的确定性候选并标 `ambiguous` 诊断。
- **数据来源**：`shots()`、`damages()`、`TickStore`（位置/视角/punch）、注入的 `demosight_domain::raycast::Bvh`、可选 `SprayReference`。
- **已知局限**：demo 不保存每颗子弹真实弹孔；用命中点、视线墙点或端点均为近似，且无法覆盖穿透、多个命中或非命中弹道的真实偏差；参考弹道是外部近似表，未注入时无参考差；16 tick 为工程分段阈值。

## 5. 命中部位

- **定义/公式**：逐条遍历 `damages()`，读取 `extra` 的原始 `hitgroup`（整数）、`dmg_health`、`dmg_armor`、`health_pre`、`health_post`。桶映射：`1 -> head`；`2 -> chest`；`3 -> stomach`；`4/5 -> arm`；`6/7 -> leg`；`8 -> neck`；缺失 -> unknown；`0/9..11/其他已识别但非五部位` -> other（neck 与 other/unknown 单独列出，不丢事件）。每桶输出 `event_count`、`sum_dmg_health`、`sum_dmg_armor` 以及逐条原始事件引用（tick、actor、target、weapon、raw 字段）；比例分母为有效伤害事件数，另列 unknown 数。
- **单位**：`dmg_health`、`dmg_armor` 为 HP/armor 点数（整数）；计数为事件数；比例为无量纲 0..1。
- **阈值**：无数值阈值；`hitgroup` 枚举严格按 awpy 3.7.0/CS2 约定，未识别值只进 `unknown/other` 并记诊断，不强行归入五部位。`health_pre` 是 awpy 估算，不用它反推伤害，不修改原始值。
- **数据来源**：`DemoDocument::damages()`（经 `map_awpy_event_from_damage` 写入的 `extra` 原始字段）；队伍和身份只作分组展示。
- **已知局限**：一次伤害事件只有一个 hitgroup，散射/霰弹/穿透可能产生多条伤害事件但仍按事件计数；命中部位不是实际骨骼命中坐标；原始字段本身以 awpy 解析为准，任何缺失/类型异常保持 unknown 并诊断。

## 6. 对枪胜负原因

- **定义/公式**：为每个 `(round, pair)` 生成一次交火（engagement）。开始条件：双方首次同时互相可见（双向 `visible_bits` 成立）或可归因首枪出现，取较早 tick。这里的“看见”都指第 0 节的“看得到”。结束条件：任一方阵亡（kill tick）、回合结束，或最后交互后 `idle_ticks = round(IDLE_WINDOW_SECONDS * tick_rate)`（默认 3.0 s）内无新交互（交互 = 该对的 visibility、shot、damage、kill 事件）。每方记录：`first_seen`（可早于互相可见的单向首次可见）、`first_shot`、`first_damage`、`first_shot_under_limit`、`crosshair_angle_deg`、`reaction_ms`、`evidence` 事件索引；`winner` 由击杀决定（无阵亡则 `Unresolved`）。
- **主因优先级**：`FirstDamage`（先命中）→ `FirstSeen`（先看到）→ `FirstShot`（先开枪）→ `FirstShotAccurate`（首枪急停达标）→ `CrosshairAdvantage`（准星角度优势 `>= 5.0°`）→ `Other`/`Unresolved`。前三项要求胜方**早于**对方，或对方一直没有做到；胜方只是“也做到了”不算。`FirstShotAccurate` 要求胜方达标而对方没有达标。取最靠前的一项为主因，其余成立的项放进 `alternatives`，都不成立为 `Other`。若双方时间差为同 tick、同一枪可归因多个目标或缺少关键数据，`ambiguous=true` 并同时输出 `alternatives`、`confidence`、证据索引；不把启发式当因果。
- **单位**：时间为 ms/tick，角度为度，胜负原因为枚举。
- **阈值**：3.0 s 无交互结束；5.0° 准星优势；精确同 tick 先手差为 0 时不能判“先”，必须标 ambiguous。回合边界/half-time 强制关闭未结束交火。
- **数据来源**：`VisibilityTimeline`、`shots()`、`damages()`、`kills()`、`TickStore`（队伍/alive/位置/速度/视角）。
- **已知局限**：这是确定性启发式归因，不是因果推断；多人交火中无目标 shot/damage 归因有歧义；道具、队友、经济、地图信息与心理因素未进入主因；界面不能把低 confidence 的归因展示成确定事实。

## 7. 道具效果

### 7.1 闪白

- **定义/公式**：逐条保留 `blinds()` 的原始 `extra.duration`（秒，f32）及 tick、actor/target、原始事件索引；`duration_ticks_derived = duration_seconds_raw * tick_rate`（仅派生）。用 TickStore 在闪耀 tick 的队伍身份区分：thrower 与 victim 敌对记为 `enemy_blinded`，同队（含 self 同队）记为 `teammate_blinded`，分别统计人数（按唯一 victim 计数）与总时长（sum raw duration，另汇总派生 tick）；每回合、每方分割。
- **单位**：`duration_seconds_raw` 秒；`duration_ticks_derived` tick；人数为唯一玩家数。
- **阈值**：不设最短剔除线；保留所有原始 blinds 事件。flash duration 是事件起始时的初始时长，不是剩余秒数，也不拿 TickStore 的连续 flash 列覆盖原始字段。`duration <= 0` 仍保留为 raw，不剔除并记诊断。
- **数据来源**：`blinds()`（`extra.duration`、`victim_steamid`、`attacker_steamid`、side）、`TickStore`（tick_rate、team）。
- **已知局限**：原始 duration 是闪光起始瞬间的初始致盲时长，实际有效致盲受转动/遮挡影响；队伍缺失时归 `unknown_team` 而非猜敌人/队友；去重后的 blinds 数量以 `DemoDocument::blinds()` 为准。

### 7.2 烟雾

- **定义/公式**：对每个活跃 `SmokeRecord`（`start_tick <= tick <= end_tick`）用中心 `position` 和半径 `140.0` Hammer units 球体，对每个可见性射线求 `ray_sphere_entry`；若球体入口距离 `< min(wall_hit, target_distance) - 1e-4` 则该线被烟先挡。若墙未先挡且至少一条目标线被烟先挡且无畅通线，则该 tick/有序对的 `smoke_blocked_bits` 置位；同时输出烟的有效区间、被挡 pair 次数与总暴露 tick；被挡次数只算视线确实穿过这颗烟的有序对，一条视线穿过几颗烟就各算一次。`visible_bits` 永远以真实墙/无烟路径为准，烟雾只为无遮挡路径增加遮挡层。
- **单位**：位置/半径/距离 Hammer units；区间/暴露 tick 为整数 tick；秒为 `tick / tick_rate`。
- **阈值**：`SMOKE_RADIUS_HAMMER_UNITS = 140.0` 是近似；在球心到射线最近点距离 `<= 140` 且入口在目标前才挡；过期（`tick > end_tick`）、未生成（`tick < start_tick`）的烟不参与。球体不处理墙穿越、烟体形状/密度衰减/边缘半透明。
- **数据来源**：`SmokeRecord`（start/end tick、position）、`VisibilityTimeline` 的墙命中/目标距离、`demosight_domain::raycast::{ray_sphere_entry, Ray}`。
- **已知局限**：真实烟雾是有体积且不规则的粒子体，球体半径 140 是计划书约定的近似；可能漏挡贴边/部分遮挡、误挡本应中路透明的视线；`SmokeBlocked` 不是精确可见性，结果带 `SphereApprox`。

### 7.3 火

- **定义/公式**：从 `damages()` 中筛选燃烧伤害武器（规范化小写后含 `inferno` / `molotov` / `incendiary` 或 `incgrenade`），按 victim、thrower、round 汇总 `dmg_health` 和 `dmg_armor` 的**原始和**与事件计数；若同回合存在活跃 `FireRecord` 覆盖伤害 tick，则附带 `fire_record_index` 归属提示（同一投掷者的火优先，再取离受害者最近的）；伤害数值本身保持 raw 精确，质量标签仍为 `ExactRaw` 或 `Derived`，不把区间归属称为空间精确匹配。
- **单位**：伤害为 HP/armor 点数；FireRecord 区间为 tick；位置 Hammer units。
- **阈值**：无伤害阈值；只认原始 weapon 名称匹配的燃烧伤害，其他伤害不混入。`dmg_health`/`dmg_armor` 是 raw 值，不重新计算护甲减免。
- **数据来源**：`damages()` 的 `weapon/dmg_health/dmg_armor/extra`、`fires()` 的 `start_tick/end_tick/position`、`TickStore` 的 tick_rate。
- **已知局限**：demo 的燃烧事件与伤害事件归因依赖 awpy 输出的 weapon 字符串；若字符串缺失/本地化则可能落入 unknown 并诊断；FireRecord 只覆盖已知火焰窗，空间归属为近似，但伤害数值本身保持 raw 精确。

## 8. 补枪与交换

- **定义/公式**：主来源是 `kills()` 中 awpy 3.7.0 的 `trade_flags`：`is_trade`（本次击杀为队友复仇）、`victim_traded`（该死者被队友补枪）、`traded_death_tick`（被补的队友死亡 tick）、`traded_steamid`（被补队友）。`trade_delay_ticks = kill.tick - traded_death_tick`；`trade_delay_ms = trade_delay_ticks * 1000 / tick_rate`。窗口 `trade_ticks = round(TRADE_WINDOW_SECONDS * tick_rate) = round(5.25 * tick_rate)`，awpy 规则要求 `revenge.tick > death.tick`、`revenge.victim == death.killer`、`revenge.attacker_side == death.victim_side`，每条死亡最多一个复仇击杀且复仇击杀不能重复使用。若 kill 缺 awpy flags，只在同回合/同队/严格窗口内按同一语义生成 `computed_fallback`，不冒充 awpy。输出每条 victim 的 `victim_traded`、匹配 revenger/victim、delay、`source` 和事件索引。
- **单位**：deadline/delay 用 tick 与 ms；SteamID/事件索引为整数。
- **阈值**：`TRADE_WINDOW_SECONDS = 5.25`（awpy 3.7.0 `TRADE_SECONDS`，`trade_ticks = round(5.25 * tick_rate)`）；同 tick（`revenge.tick == death.tick`）不算 trade，超窗（`delta > trade_ticks`）不算，跨回合/非同队/非击杀者复仇不算。恰好 `delta == trade_ticks` 算（符合 awpy `>` 比较）。无击杀数据为 `unknown` 而非 false。
- **数据来源**：`kills()`（含 `extra` 的 `is_trade/victim_traded/traded_death_tick/traded_steamid/trade_source`），TickStore 的 tick_rate 与队伍。
- **已知局限**：trade 是 awpy/同队击杀启发式，不区分是否真实战术补枪，不能识别助攻/换人/经济交换的语义；awpy 输入顺序只影响同 tick 多条 eligible death 的匹配优先级，结果带来源与歧义诊断。

## 9. 经济决策

- **定义/公式**：逐条读取 `DemoDocument::round_economy()` 映射的 `RoundEconomyRecord { round_num, side, equipment_value, raw_buy_type, normalized_buy_type, n_players, source }`。对每 `(round, side)`：手枪局由 awpy pistol 规则（首回合及第一次换边后的首个回合，awpy 在 `round_economy` 内判定）标 `Pistol`；其余 `equipment_value < 5000` 为 `Eco`，`5000 <= equipment_value < 20000` 为 `Force`，`equipment_value >= 20000` 为 `Full`。`recomputed_buy_type` 用该阈值重算，与 `normalized_buy_type` 比较得 `matches_economy_rules`；输出 raw/归一化/重算类型、n_players、每队每回合决策和不一致计数。
- **单位**：`equipment_value` 为整数美元口径（demo 内游戏货币）；阈值为 5000 / 20000；比例/匹配为布尔值。
- **阈值/来源**：阈值与 awpy 3.7.0 `BUY_ECO_MAX = 5000`、`BUY_FULL_MIN = 20000` 相同；`BuyType` 映射 `pistol -> Pistol`、`eco -> Eco`、`force -> Force`、`full -> Full`、未知保留 `Unknown` 并记诊断。awpy 的 `equipment_value` 是 freeze-end 快照的整队装备价值，不是现金余额，不 overlays TickStore money 私算。
- **数据来源**：`DemoDocument::round_economy()`（懒读取 awpy `Parser::round_economy()`，成功缓存；失败产 `Unavailable` 诊断）；无需回放时的缓存命中不得调用 awpy。
- **已知局限**：awpy 的“手枪局”按首回合和首次换边检测，不识别 overtime 所有换边；刀局/无 freeze-end 快照不产生记录，保持缺失不补 0；装备价值是价值而非实际花费；`n_players` 受快照可见玩家数影响。

## 10. 走位

- **定义/公式**：坐标保持 Hammer world XYZ。对 `TickStore` 的存活、`pos_valid`、非 airborne 行生成 `standing` 分布；对 `kills()` 的 victim 取击杀 tick 的 TickStore 位置生成 `death` 分布；对 `shots()` 中枪械的 shooter 取开火 tick 的 TickStore 位置生成 `shot` 分布。XY 网格单元 `(floor(x / 256), floor(y / 256))`，另存该单元 z 的最小/最大/均值、事件计数、每回合计数和示例 tick/事件索引；同时汇总三类的原始位置列表（超过 `max_movement_samples` 时按固定 tick 间隔在整场均匀抽取，并记诊断）。
- **单位**：位置 Hammer units；网格边 `MOVEMENT_GRID_HAMMER_UNITS = 256.0` Hammer units；计数为样本数。
- **阈值**：256.0 网格只是聚合，不是地图区域、炸弹点或通行性判定；`alive == false`、`pos_valid == false`、缺 tick 或 airborne 不计入 standing；缺位置不补 0、不插值。
- **数据来源**：`TickStore` 的 `alive/pos/pos_valid/flags/team`；`kills()`/`shots()` 仅用于事件关联和 tick。
- **已知局限**：网格分布不能推断可达区域、站位意图或地图控制；TickStore 采样频率与传送/出生切换会形成离群格；空中判定受 `flags` 精度影响；不把渲染坐标或 2D 地图坐标写回结果。

## 11. 可追溯性与实现约束

- 所有公共结果 `Serialize/Deserialize`，带 `schema_version`、`analysis_format_version`、`tick_rate`、`first_tick`、`last_tick`、`player_order` 和 `diagnostics`。
- 逐 tick 位图布局：`pair_index = observer_index * player_count + target_index`；`word = tick_index * words_per_tick + pair_index / 64`；位 `pair_index % 64`。稠密行按 `[first_tick, last_tick]` 全量生成，死亡/无效对保持 0；`visible_bits`（头或胸畅通）、`head_bits`、`chest_bits`、`smoke_blocked_bits`、`unknown_bits` 分开存。
- 结果按 tick 或 tick 区间保存，事件引用以 `DemoDocument` 去重后的 owner 序列索引为准；去重后的直接字段不重算。
- 缓存键必须包含源 `CacheKey`、`analysis_format_version`、碰撞摘要和武器表指纹；不完整/损坏缓存删除后重建，不返回部分结果。算法/阈值/字段语义变更必须递增版本。
- 可用单测与自动验收证明本文件列出的十类指标、字段和阈值；不把近似结果描述为精确结果。
## 12. 实时与性能实现说明

- 可见性逐 tick 在可用 CPU 并行度 >=4 且碰撞网格非空时按连续 tick 块并行，每 worker 持有独立 RaycastScratch，结果位图按 OR 合并；线程 panic 转为显式 VISIBILITY_WORKER_PANIC 错误，不静默返回部分结果。
- 30 分钟验证以 release、真实地图碰撞（de_mirage）和完整指标主流程为准；本次实测结果写入 docs/batches/C1-evidence/ac4-perf.json。
