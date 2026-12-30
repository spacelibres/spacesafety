# SpaceSafety Rust 库与调用入口

### 一次性 Rust 验收

在仓库根目录运行 `cargo verify-rust`。别名启动 release 工具的 check-rust 子命令。需要已安装 rustfmt、Clippy、wasm32-unknown-unknown 和已构建的 SpaceEyes 资源。工具将七个包的子进程 CARGO_TARGET_DIR 和 CARGO_BUILD_BUILD_DIR 指向同一个新建的系统临时目录，设置 CARGO_INCREMENTAL=0。应用另测 http 特性并打开 SPACE_SAFETY_WEB_ASSETS，MCP 另测 catalogue 特性。该命令不发布、推送或覆盖服务程序。

运行前确认系统临时盘有冷编译空间，检查日志中 temporary verification cache 所示目录。普通失败也会清理，清理失败会报告路径。强行结束进程时先确认目录归属和是否还有使用者。不要删除其他任务的缓存。常规 cargo build 仍使用调用者指定的目标目录。

### 三维显示数据

`data-schedule --reference` 可在无 HTTP 功能的 Rust 服务中维护最新的 EOP 显示片段。Web 进程以同一 SPACE_SAFETY_DB 读取。预报不进入 earth_orientation，不改变观测计算接口。

### Spacebook 跨格式覆盖

`feed_checks[].orbit_reference` 对应 `assessment::feeds::OrbitReference`。objects 是当前格式的编号数，json_objects 是对照时 JSON 投影的编号数，shared 是交集大小，json_received 是基准接收时刻。仅展示与该来源最近成功请求匹配的结果，不按不同格式累加卫星数量。

### 来源写入状态

全局评估的 `feed_checks[].publication_failure` 对应 `assessment::feeds::PublicationFailure`。仅在最后确认之后有可明确归类的最新失败时提供，取值为 storage_full、storage_failed 或 snapshot_rejected。若同刻存在互相矛盾的失败类型则省略，成功重新确认后清除。缺失该字段时仍应核对 failure_after_confirmation 和 state。

### 低轨碎片分组

全局 `assessment::read` 的 `debris_families` 对应公开 CelesTrak 专项分组。每个 `DebrisFamily` 提供 source、name、launch、objects、participants 和 shared。Rust 调用方可直接取 ids、participant_ids、shared_ids，按 NORAD 递增且去重。MCP 不序列化编号数组。用 source 查同一评估的 feed_checks。列表只含至少一条成功核对的组，缺组不能当成零碎片。

### 交会复核时窗

`leo_assessment.cdm_windows` 随 CDM 评估提供。缺失时保留未知状态。`within_6h`、`within_24h`、`gaps_24h` 各提供事件和去重目标数。Rust 保留场景选择所需的 ids，序列化时省略。三项原因计数可重叠。`next_gap` 按最近接近时间、编号对排序取首条，recent_epochs 与 ids 逐项对应。

### 三维场景来源摘要

`scene_preview` 和全局 `assessment::read` 的 `feed_summary` 提供 total、attention、primary_total、primary_attention 和 primary_issues。每个接口只计一次，预览不返回逐接口详情。预览中缺失摘要表示核验记录不可读，不能解释为无缺口。使用 `FeedCheck::primary`、`FeedCheck::attention` 复用判断。

### 各来源核验时间

在只读事务内调用 `spacesafety_catalogue::assessment::feeds::FeedCheck::read(&tx, at_ms)`。仅查询核验记录与周期配置，无须载入轨道、全量评估或联网。全局评估和 MCP `leo_assessment` 也返回 `feed_checks`。每项给出固定 id、label、group、confirmed、failure_after_confirmation、limit_minutes 和 state。state 为 current、stale 或 unconfirmed，后续失败单独记录。时间均为 UTC。

### KeepTrack 同源摘要

全局 `keeptrack_summary` 比较 KeepTrack 交会摘要与未按距离或速度筛选的 SOCRATES。仅统计未来 72 小时、至少一方属于低轨编目的有效记录，按无序 NORAD 对和确切接近时间去重。匹配要求同对、同窗口、时差不超过 10 分钟。received_at 为摘要接收时间，超过 24 小时标旧。无可核验的完整表时 matched 和 unmatched 为空。摘要缺失、混批或超过 4096 行保护上限时不对照。Rust 可查 unmatched_ids，序列化只传统计。两份快照可能不同步，不能合计或视为独立观测。

### 单星多来源位置对照

在同一只读事务调用 `assessment::OrbitComparison::read(&tx, utc_ms, norad)?`，或读取 `target_review` 的 `orbit_comparison`。只比较与 SATCAT 完整国际标识相符的普通 GP（不晚于评估时刻且不超过 7 天）和最近可选的 SupGP（不超过 24 小时）。使用 SGP4 在 as_of 的 TEME 位置求三维欧氏距离。完全相同的根数合并来源。differences 的 groups 为从零开始的两个组下标，网页从 1 编号。max_separation_km 在不足两组时为空。gaps 记录未参与的来源与原因。SupGP 只有未来段时无可选段。不能从来源数量推断独立性，或由分歧认定误差、机动或碰撞风险。

### 交会目标的轨道时效

`assessment::read(&tx, utc_ms)?.participant_epochs` 对完整交会参与目标去重，包含非低轨对端。无交会来源或未接入根数表时为 None。取不晚于评估时刻的最新普通历元，合格 SupGP 可补入近期组。用 `ids(EpochAge::Recent)`、`Delayed`、`Old`、`Unavailable` 读取 ≤24 h、(24,72] h、>72 h、无可用历元四组编号。只有一个交会来源时 `shared_gaps()` 为 None，否则返回至少两源涉及且不属于近期组的编号。该子集与后三组重叠，不能相加。历元存在不保证可传播或可在公开地球定位。

### 环境对照

全局与单星评估均提供 `last_observed` 和 `solar_xray`。也可在同一只读事务调用 `assessment::SolarFlux::read(&tx, utc_ms)?`。NOAA GOES 0.1–0.8 nm 的 `flux_w_m2` 以 W/m² 表示。过去 24 小时从评估时刻向前分 1440 个一分钟区间，计有样本的区间数。超过 30 分钟标旧，窗口外仍可查到最后观测，峰值为空。Rust 提供窗口内曲线样本，序列化仅保留摘要。地磁采用最近完整观测日，超过两天标旧。

### 预警时间

`Assessment.alert_clocks` 包含 cdm、tip 和 socrates 的 AlertClock。confirmed 为最近成功或未变化的核验时间，SOCRATES 也可使用已接收快照的时间。latest_issued 为 CDM 或 TIP 表内不晚于评估时刻的最新签发时间，与具体交会的 issued 分开；SOCRATES 不提供此字段值。state 仅描述同步，分 current、stale、unconfirmed。超过 limit_minutes（分别 180、1560、960 分钟）标为过期。不能由同步正常推断目标安全或消息仍然有效。

### 交会分类

`assessment::read` 为 local_sweep、cdm、socrates_within_1km 分别返回 `by_kind`。每个 EncounterGroup 的 kinds 是按 ObjectKind 顺序规范化的无序类型对，events 是来源内归并后的在窗事件数。未出现的组合省略。原始 Batch::summary 缺少编目时 by_kind 为空值。单条事件 kinds 和本地 closest_kinds 按双方编号排列，后者与 closest 同下标。分类读取当前 SATCAT，缺失、重复编号或未识别类型记 unknown。

## 低轨安全总览

`assessment::operator_inputs(db, at)` 返回按编号去重的近 24 小时 SupGP。普通 GP 历元覆盖仍保留在 `population.recent_elements`，`recent_by_source.supgp` 是合格补充覆盖，`recent_supgp_only` 是不在普通覆盖内的增量，`recent_including_supgp` 是两者并集。均按目标计数，不表示观测次数和轨道精度。

`leo-sweep` 在原始轨道之外用严格更新的 SupGP 执行第二轮，其余目标沿用首轮输入。两轮采用完全相同的已筛查对象。若没有更新输入，保留单轮。读取 `local_sweep.comparison` 时，baseline_only + updated_only + both = events，unchanged 是 both 中两轮轨道输入相同的子集。比较仅针对仍待发生的记录，按同一目标对、时差不超过 120 秒一一配对。`comparison.closest` 与 `closest` 下标一致。两轮均命中时显示较小距离，若输入不同，另一轮保存在 other。速度、公开预报匹配和多源复算以显示记录为准。

`assessment::read` 在同一读事务里给每个 `local_sweep.map_events` 填入 `review`。网页和 Rust 读取全部未发生事件，MCP 和 CLI 通过 `local_sweep.verification.closest` 读取按原始距离排序的前十项。每项记录双目标编号、原始 TCA、各组复算距离和时差、输入历元、SupGP 分组及不可用原因。独立运行 `leo-sweep` 的原始摘要尚未复算，`verification` 为空。

按事件互斥计数，`outside` 为至少一项复算超过 1 公里，`multiple_within` 为至少两组均不超过 1 公里，`single_within` 为唯一一组且不超过 1 公里，`unavailable` 为没有极小值。每组必须来自同一数据产品。两颗卫星可分别来自不同运营方的 SupGP 分组，同历元有冲突则拒用。仅完全相同的双目标输入合并。结果不代表统计独立或轨道精度。

Rust 调用方通过 `assessment::read` 的 `local_sweep.map_events` 读取完整的未发生近距事件，最多 2048 项。每个 `MapEvent` 包含双方 SATCAT 名称及 `approach`，编号、来源和历元按同一下标对应。名称缺失时使用编号。序列化跳过地图列表，`closest` 仍限十项。网页分组展示 CDM 与 GP，同一目标可出现在多个事件里。

`spacesafety_gp::sweep::one_hour(&elements, start, || false)` 接受唯一 NORAD 的整组根数和 UTC 起点，返回相对于输入的索引。排除项见 `excluded_indices`。应用层运行 `spacesafety leo-sweep --dry-run` 只读试算，`--once` 写入唯一批次，`--loop` 每轮结束后等待半小时再算。内核每 512 个对象检查取消条件，90 秒为协作式预算。

CDM 与 SOCRATES 的 `fit_coverage` 仅统计 shortlist。unavailable、single、multiple 按不同双目标轨道输入产生的有效结果数分组，三者加 unlisted 等于 events。earliest 单列不加总。cross_check 或 check 内的 `input_gaps` 按站点列出 norad_id、reason、epoch。identity 包括缺编目和国际编号不匹配，epoch 表示被排除记录的历元，不能当作已采用。gaps 保留每站首个问题，传播失败和窗口边界属于目标对。不同输入可能来自相同观测。

`leo_assessment` 的 `bands` 按 SATCAT 近远地点平均高度分为 20 个左闭右开的 100 km 区间。`recent_including_supgp` 是 24 小时内 GP 和有效 SupGP 的去重覆盖数，`recent_supgp_only` 是仅由 SupGP 新增的数量。未接入时保留未知。根数新鲜度不代表定位精度或碰撞概率。首页按需请求 `GET /bands/{lower_km}` 获取编目编号数组（0 至 1900，步长 100），只在地球上显示场景中已有位置的交集。

时效筛选使用 `epoch_gaps`。按 NORAD 取三站最新、可解析、非未来的 GP 历元，合格 SupGP 只补近 24 小时。与 `recent_including_supgp` 互斥的三项分别为 `over_24_to_72h`、`over_72h` 和 `unavailable`，合计加近期数等于目标数。未接入时整个字段为空。按请求时间查询 `GET /bands/{lower_km}/{recent|delayed|old|unavailable}` 或调用 `assessment::band_by_age`。时效不验证身份和传播能力。弹窗柱高保留总体数量，选定时效后淡化无匹配的高度带，点击后显示可定位数量与该组总数。

当前公开地球将合格 CelesTrak SupGP 与原有公开轨道按完整记录比较。要求地球在轨、国际编号一致、非未来且不超过 24 小时，同历元冲突不采用。仅在缺少可用主输入或 SupGP 历元严格更新时尝试，传播失败保留可用主输入。受限地球、历史定向快照与 `leo-coverage` 仍用原有口径。交会图层的分子是本次快照能显示的位置数，分母是请求时涉及的唯一编号数。缺位置时在待复核目标对话框展开 3D 项，按编号查看时效、身份核验或传播缺口及单星报告。位置和覆盖数均不代表碰撞概率。

全局 `leo_assessment` 或 `spacesafety leo-assessment` 中，`participant_coverage` 给出可用来源数 `sources`，以及至少 1、2、3 个来源涉及的独立目标数 `distinct`、`shared`、`triple`。三项是包含关系，不可相加。CDM、严格 SOCRATES、有效本地短窗的对象分别去重后，对全部参与者按 NORAD 统计来自至少一个、两个、三个来源的目标数。只取各自原有时窗，来源不一定独立。matched 是事件对照结果，不能作为第四个来源。不同时间或不同对手也会产生同一目标，不能据此断言交会一致或风险高低。参与来源不足时返回缺失，区分确认空集。 Rust 读取编号用 `use spacesafety_catalogue::assessment::{ParticipantCoverage, ParticipantGroup};`，在同一读事务调用 `ParticipantCoverage::read(&tx, utc_ms)?.ids(ParticipantGroup::Shared)`，或复用已有报告的 `participant_coverage.ids(...)`。编号不随 MCP 返回。

完整交会目标用 `leo_assessment.encounter_layers`，按 `cdm`、`socrates`、`matched`、`local` 分开读 `events` 和 `objects`。前两项覆盖未来 72 小时，SOCRATES 限 ≤1 km 且 ≥1 km/s。matched 统计同一无序目标对且接近时刻相差 ≤10 分钟的 CDM，每条归并后的 CDM 最多计一次。双方都须在窗口内。local 使用最近有效批次的剩余时段。双方编号去重，可能含非低轨对方。未接入或无可用批次为 null，零条不能推断安全。交会预报匹配不证明观测独立。MCP 省略编号数组。按需用 `assessment::encounter_layer` 或 `GET /encounters/{cdm|socrates|matched|local}` 读取编号，按请求 UTC 计算，快照位置不能当成交会位置。

全局与单星 `tip` 为未来 72 小时最新再入预报，缺源为 null。`previous.delta_seconds` 正值表示推迟，`conflicting` 表示同版时刻不一致。`cdm`、`socrates`、`local` 各自提供关联事件数、`next_tca` 与 `after_prediction`。冲突时不计算时差或预报后数量。事件可能重叠，不能相加或自动排除。`last_observed` 是历史环境背景，不能据此推断实际再入。

CDM 的 `screen_counts` 对截短前的未来 72 小时事件做互斥分类。`matched` 与三维匹配图层一致，要求无序编号相同、TCA 差 ≤10 分钟、SOCRATES 距离 ≤1 km 且相对速度 ≥1 km/s，按现有规则归并。原始同窗但未保留为 `not_retained`，同对其他时刻为 `different_time`。无同对记录时用 `separate`、`one`、`neither` 区分两者分开出现、仅一个、都未出现。单事件 `screen_evidence.seen` 顺序与 `ids` 一致。`matching_screen` 优先提供严格匹配，否则可提供同窗原始记录，必须结合 `screen_evidence.status` 阅读。缺源省略字段。出现情况只覆盖本机该时段，不代表双方在役、独立观测或安全结论。

```rust
use spacesafety_catalogue::assessment::{Review, ScreenStatus};
fn compared(cdm: &Review) -> Option<usize> {
    cdm.screen_counts.as_ref()?.get(&ScreenStatus::Matched).copied()
}
```

首屏预览中，结合 `cdm_clock` 读取 `cdm.next_tca` 和来源标记的 `cdm.emergency_events`。结合 `tip_clock` 读取未来 72 小时的 `tip`。总数包含冲突，`within_24h` 与 `next_prediction` 排除冲突。再入时间是预测值。区分 `last_observed` 的观测日与 `solar_xray.latest` 的观测时刻，核对各自时效。

首屏轻量查询用 `spacesafety leo-assessment --preview`、MCP `leo_assessment {"preview":true}` 或 Rust `spacesafety_catalogue::assessment::scene_preview(&tx, utc_ms)?`。不与单星编号合用。`cdm` 为近期交会计数，需结合 `cdm_clock` 判断时效。`marker_pairs` 最多取 100 对 CDM，无可用标记时可取最多 2048 对本地筛查结果，来源见 `marker_source`。缺失不代表安全。完整复核使用无参数查询。

低轨全编目核查使用 Rust `assessment::LeoPositions::read(&tx, at_ms)?`、CLI `leo-assessment --positions` 或 MCP `leo_assessment {"positions":true}`。此模式单独调用，不与单星和预览参数混用。三维高度带窗口展开「同一目标最大位置差」后才请求。对同一批低轨 SATCAT 目标，`recent` 仅比较均在近 24 小时内的不同根数，`all` 允许普通 GP 最长七天，SupGP 仍限 24 小时。各自的 `compared + one_fit + unavailable` 均等于 `objects`。两组有重叠，不能相加。各自的 `largest` 是同一时刻预报分歧最大的至多十个目标，不能当成交会风险排名。缺少整个根数数据源时返回错误。

用 Rust `assessment::read`、CLI `leo-assessment` 或 MCP `leo_assessment {}` 的 `participant_positions` 查看全部去重交会目标在 `as_of` 时刻的预报分歧，包含非低轨对端。未接入交会来源或根数表时为 null。普通 GP 限七天、SupGP 限 24 小时，排除未来历元、身份不符和无法传播的输入，相同根数合并。三组 `compared`、`one_fit`、`unavailable` 合计等于参与目标数。Rust 通过对应的 `*_ids()` 获取成员。仅有一组无法比较，不能记作零差异。按 `largest` 检查最多十项同一目标 SGP4/TEME 三维最大位置差（km），展开距离可查两组来源和历元。此差值与最近接近距离、实测误差和碰撞概率均不同。单星另查可能使用更晚的时刻。

交会复核窗口的时钟图标下可按近期根数来源定位目标。读取 `participant_epochs.recent_providers`，四项之和等于 `participant_epochs.recent`，仅在有交会与历元覆盖信息时提供。Rust 用 `provider_ids(RecentProvider::Multiple)` 等取得该组去重编号，包含非低轨交会对端。根数分发站点和预警来源分开看。切勿把多站覆盖当成独立观测或轨道一致。

在同一只读事务中用 `assessment::read(&tx, at_ms)?`、CLI `leo-assessment` 或 MCP `leo_assessment {}` 读取 `population.recent_providers` 和各项 `bands[].recent_providers`。按编目编号归并近 24 小时非未来历元，`celestrak_only`、`space_track_only`、`spacebook_only`、`multiple` 互斥，合计为 `recent_including_supgp`。无可用来源表时为 null。CelesTrak GP、碎片补充和 SupGP 共算一站。这里只统计本机已有分发渠道，不能推断独立观测、轨道一致或碰撞概率。按需查询 800–900 km 的多站编号用 `assessment::band_by_provider(&tx, 800, at_ms, assessment::RecentProvider::Multiple)?`。网页对应 `/bands/800/multiple`，其他后缀为 `celestrak`、`track`、`book`。

首屏的 `spacebook_analyst_ids` 只列出本轮标记中被 Spacebook 名称明确标记为 `Analyst Sat` 的临时编号。单目标 `spacebook_analyst_id` 为 true 时应核对身份，false 仅表示名称中没有该标记，null 表示没有可读名称或来源不可用。不能以编号范围、未知名称或多站同号推断正式身份。Rust 可用 `spacesafety::catalogue::fusion::is_analyst_name("42 - Analyst Sat")` 识别来源标记。数据流提示按 `feed_summary.attention` 统计，`primary_attention` 是其中主要来源子集。

三维首页首次打开安全、交会、高度带或再入时才读取 `/scene/safety?lang=zh-CN`，返回同一读事务生成的 `badge` 和 `report`。该结果可能比首帧更新，在本页内复用，刷新页面可重新获取。

单星查询用 `spacesafety leo-assessment 22366` 或 MCP `leo_assessment` 参数 `{"norad_id":22366}`。传 1 至 999999999 的整数，不接受文件路径。Rust 调用 `spacesafety_catalogue::assessment::target_review(&tx, utc_ms, norad)`。公开交会按编号筛选后优先列出最多 100 条 CDM 与 12 条 SOCRATES，另有最早一项。每项 `cross_check` 给出未重复的双目标根数估计和缺口。本地 `local.events` 以距离排序，`local.checks` 按相同顺序核验前十项，可用 ids 与 tca 复核对应关系。SupGP 双目标复算仅用于本地短窗。缺数据不能推断安全，跨来源不加总。MCP 保留 384 KiB 限制。

`leo-assessment` 与 MCP `leo_assessment` 的 `local_sweep` 只返回批次内仍未发生的事件数量及最近距离最小的十项。覆盖缺口按缺根数、身份、历元、传播或参数错误分列。匹配使用计算时库中任一公开 CDM 和 SOCRATES 记录，含修订，CDM 排除未来发布。比较不额外限制上游预测距离或速度。缺表返回空匹配统计，有表时的零只表示本地未匹配，另核对来源更新时间。

使用 `spacesafety pod-validate 2026-12-22` 只读回测，追加 `--apply` 原子更新本地唯一一批摘要。需要对应 UTC 日的 Spacebook 2LE 归档、随后四日及次日零点的实测 EOP 和公开网络。每批读取 8 个列表与 8 份产品，每份分别限制 64 KiB 和 2 MiB。无定时下载，评估接口仅读 SQLite。

`Assessment.pod_validation` 返回按日排列的 Sentinel‑1C、1D 成对窗口。空数组表示无可用回测。起止时刻为实际采样 UTC，页面时长从归档时刻算起并向外取整到小时。SGP4 输出 EME2000 近似 GCRS，再转地固系。每 60 秒比较一次三维位置，RMS 为距离平方均值的平方根，P95 取向上取整的排序位次。结果包含参考产品名和双侧 SHA‑256。事后实测地球定向、参考产品误差和参考系近似均影响结果，不用于厘米级定位或碰撞概率校准。

### 运营方补充轨道对照

Rust CLI `sync-supgp --once` 逐组下载 [CelesTrak SupGP](https://celestrak.org/NORAD/elements/supplemental/) 的运营方星历拟合根数，`sync-supgp --loop` 前台运行并间隔 6 小时复查。单组使用 `sync-supgp supgp-oneweb`，后缀可选 starlink、oneweb、iridium、planet、kuiper、ast、css、eumetsat、iss。采用既有公开同步台账和 HTTP 条件请求。未到期、停用、失败和下载成功分开。每组独立事务，旧数据在输入被拒绝时保留。只存当前 CSV 的传播字段、身份、来源和 RMS，保留多段，不存原文和 OCM。数据库路径同 sync-public，评估进程必须能在自己的只读快照访问相应表。

`operator_coverage` 按 feed 分组。每个目标选择评估时刻之前或当时的最近一段，要求与 CelesTrak SATCAT 的编号和完整国际标识都一致。matched_leo 为已匹配的严格低轨数，recent_supgp 另要求最近一天和传播成功。compared_leo 还要求普通 ct_gp 同样符合条件。汇总按编号去重。双方以 SGP4 在 as_of 时刻的 TEME 坐标计算三维欧氏距离，median_km 取中位数，p95_km 取向上取整的第 95 百分位。清单中单个目标的 fit_differences 给出来源、双方历元和对照时刻。未对照不补零。供应方拟合误差、未包含的机动及历元差均可能影响结果。位置差不能当成机动证据、误差真值、交会距离或碰撞概率。

报告中两类 shortlist 和 earliest 事件都包含 cross_check。estimates 每项对应一对不同的普通 GP 输入，包含 sources、按 ids 顺序的 epochs、复算 tca、相对上游的有符号 offset_s、miss_km 和 speed_km_s。gaps 按来源记录 missing、identity、future、limit、invalid 或 boundary。复算使用相同 UTC 时刻的 TEME 位置，先按 5 秒步长扫描前后 120 秒，再细化最小值附近的区间。数值精度不等于轨道精度。只适合已知事件复核，无法证明其他时段安全。

同站配对，不拼接不同站点的轨道参数。按完整传播输入去重，无法确定不同输入是否源自独立观测。参考 [CelesTrak SOCRATES 方法说明](https://celestrak.org/SOCRATES/)，最近距离没有包括位置协方差，不能作为碰撞概率。实库抽查可设置 SPACE_SAFETY_DB 后运行 `cargo test --locked --manifest-path catalogue/Cargo.toml --lib compare_dense_grid -- --ignored --nocapture`。

Rust 调用 `spacesafety_catalogue::assessment::read(&tx, utc_ms)`，参见 `catalogue/examples/assessment.rs`。使用同一个只读事务。CLI 为 `spacesafety leo-assessment`。启用 catalogue 的 MCP 在配置绝对路径 SPACE_SAFETY_MCP_DB 后提供无参数工具 `leo_assessment`。网页 `serve-web` 默认仅监听 127.0.0.1 的 3001 端口，SPACE_SAFETY_WEB_PORT 可以指定其他本机端口。

评估基于当前库的快照，指定时刻定义计算窗口，不保证复原历史库。见 [评估与验收](LEO-SAFETY-ASSESSMENT.md)。按无序编号对与最早接近时刻起算的 10 分钟窗口归并修订，取通报时间最新的一条。时间相同则优先上游紧急标记和较高的已知 Pc。显示未来 72 小时至少一方属于严格低轨的记录，优先上游紧急、24 小时内、较高 Pc 或较小筛查距离，最后按接近时刻排序。CDM 最多列 100 项，SOCRATES 最多列 12 项。10 分钟是归并启发式，可能遗漏超窗修订或合并独立事件。

SOCRATES 单独统计距离不超过 1 公里且相对速度至少 1 公里每秒的事件。与 CDM 配对时在完整 SOCRATES 表内寻找同一编号对、预报时刻相差不超过 10 分钟的最近一条，不以距离作配对依据。报告的是两种预报，不能视为观测真值。公开通报有覆盖限制，零条也不能证明没有危险。

## 重放 Spacebook 归档到多源表

`spacesafety sources-refresh --no-download --only spacebook-entity-tle,spacebook-xp-tle` 预览最新两份本地归档。可选其中一份。默认按当前 UTC 向前取 30 天，`--max-age` 可设 1 至 365 天。未来历元暂缓，身份缺失、冲突、重复对象、已衰减目标、失效账户关联和旧历元单独计数。每份文件至少 20,000 组，最多 120,000 组，最大 32 MiB。每行校验位、模型、文件名中的摘要前缀和 UTC 采集时间均需通过检查。

确认需要逐对象读取原文时追加 `--apply`。此操作会在已有兼容库中保存每个来源的最新 TLE，增加存储占用。仅做模型对照时直接使用 `sources-compare --spacebook-tle` 即可。常规同步不会自动调用重放。该命令不访问网络，不更改上游刷新时间，不接受 OCM。生产库需先具备对象、轨迹、目录、来源和流序号表。分库写入要求主库与轨迹库均使用回滚日志，遇到 WAL 会拒绝写入，程序不会更改日志模式。

同一 NORAD 的不同来源共享对象，保留各自的轨迹 ID、目录和 object_sources 记录。已有对象的名称、账户、机动性和半径保持不变。新对象沿用旧脚本的 catalog 账户及 RCS 分级假设，LARGE 取 5 m，SMALL 取 0.5 m，VERY SMALL 取 0.2 m，其他取 1.5 m。机动标记按 PAYLOAD 推定。这些默认值不能作为物理测量值。XP 不填 B*，不支持普通 SGP4。此次重放仅支持上述两个来源，其他来源继续使用原有入口。

## 历史多源根数

单库沿用 SPACE_SAFETY_DB。指定 SPACE_SAFETY_BASE_DB 或 SPACE_SAFETY_DATA_DIR 时，`sources-compare` 只读连接 SPACE_SAFETY_ORBIT_DB，默认在数据目录下读取 spacesafety-orbits.sqlite。分库时主库负责账户、身份、目录及轨迹元数据，轨迹库的 trajectory_files 提供历史根数和运营方文件。轨迹库路径错误、缺表或误指含账户及目录表的主库会报错。不会创建空库，也不会把主库旧原文作为备选。

`sources-compare` 先读已核验的来源表和显式指定的归档。缺少该来源时，按 object_sources 的来源、编号和历元匹配历史 TLE。catalog 上传须由同一对象和来源的 catalog 记录选中。definitive 上传在该来源没有目录记录时也可用。两种上传均须匹配对象所属账户。读取 Spacebook 的普通 TLE、OMM 所附的 TLE、XP 和 Space-Track 根数。XP 仅报告 unsupported_xp。模型与来源不符时报告 model_mismatch。历史三行文本的名称不作为身份依据。

## 单组双行根数

独立示例可用 `cargo run --locked --offline --manifest-path gp/Cargo.toml --example inspect_xp` 验证。需预先缓存依赖。示例不读取本地数据库。

在 Rust 中调用 `spacesafety_gp::tle::inspect(line1, line2)`，两行均保留 69 个 ASCII 字符，不含换行。返回的 `tle::Record<'_>` 借用原行中的三个模型字段。列号从 1 开始，包含两端。fields_34_43、fields_45_52 和 fields_54_61 保留符号与空格，不跨模型转换。其余字段包含 NORAD、可空 COSPAR、分类、UTC 历元、模型编号、根数组号、角度、偏心率、日均圈数和圈次。只需提取候选身份时可用 `tle::identity`，它不验证校验位和第二行。

MCP `inspect_tle` 输入只有 line1、line2。输出 record、model 和 propagated。类型 0 的 sgp4 标签表示模型类型，未执行初始化。类型 4 标为 unsupported_xp。任一行校验失败会拒绝整组。成功解析不代表目标身份已经跨站确认，也不能证明根数新鲜。

## Spacebook TLE 归档

通过 `spacesafety sources-download --status --only spacebook-entity-tle,spacebook-xp-tle` 核对可用时间。按授权将 --status 换成 --sweep --concurrency 1 更新到期来源。`spacesafety sources-compare --spacebook-tle --leo --all` 只读 data/archive 下已发布的最新两份归档，按原有入选编号追加对照，不增加主目录记录。单目标使用 --norad 替代 --leo --all。缺档、摘要前缀不符、重复编号、格式与模型错配、校验位错误或记录少于 20,000 组时整份拒绝。每份上限 32 MiB、120,000 组，只保留选中编号的必要参数。

普通 type 0 必须通过编号、国际编号、来源隔离与模型检查。type 4 标为 unsupported_xp，不送入普通 SGP4。spacebook_tle 中的 matched_norad 仅为编号命中，实际可用性见 source_status。later_than_archive 和 older_than_seven_days_at_archive 以归档文件名的 UTC 秒为基准，统计整份归档。历元并非观测时刻。同站 OMM 和 TLE 保留各自精度与发布批次，不能计为独立观测。

## 运营方轨迹逐点核对

使用 `spacesafety sources-compare --operator-arcs --leo --all` 对当前正式低轨轨迹逐点比较。默认按已选轨迹的 NORAD 采样，单个目标可用 `--operator-arcs --norad 100002`。operator_arcs.candidates 统计正式候选，shared 只计其中有多个来源的目标。skipped 给出缺少根数、缺失轨迹和身份等问题。details 最多返回 20 个对象，汇总统计覆盖全部入选对象。

Rust 库入口为 `MeanElements::compare_arc(operator_norad_id, points)`，迭代器每次产出一个 `spacesafety_gp::arc::Position`。示例见 gp/examples/compare_sources.rs。MCP 工具 compare_arc 取 elements、operator_norad_id、frame 和 points。frame 固定 EME2000，points 含 1 至 1,024 个按 UTC 毫秒严格递增的 epoch_ms、position_km，位置单位公里。只接受相同 NORAD 编号。

每个真实采样点均独立传播，距根数历元超过七天时不外推。早于根数的点单列，其余按 [0,6)、[6,24)、[24,168] 小时分组。均方根按每点等权，失败和越界不进入分母。没有合格点时距离为空。同一对象参数及历元完全相同的根数只计算一次，保留每个来源的标签，不能把各站样本数相加。运营方星历可能包含未来预测。结果表示两种轨道表示之间的分歧，不能视为独立观测精度、机动判定或碰撞风险。

## 多来源轨道一致性

运行 `spacesafety sources-compare --leo --all` 对低轨目标比较当前快照。省略 --leo 覆盖全部轨道。默认按 NORAD 升序每隔 ceil(候选数 / 2000) 项取一个，--sample N 更改样本上限，--all 不抽样。--leo 先用 SATCAT 的严格低轨分类筛选再抽样，缺失 SATCAT 时失败。精确查询使用 `spacesafety sources-compare --norad 44714,25544 --verbose`，与抽样、--all、--leo 互斥。--verbose 返回前 20 项明细，三个排行上限从 15 提高到 50。

shared 为至少两个来源提供候选的编号数，compared 为实际检查的编号数，with_positions 才是至少两处有效位置的数量。最大位置差排序见 largest_separations，按天折算见 worst。单独检查 suspects 和 source_status，不能只看总数。中位数和 P95 使用升序下标 floor(q × n)，无样本时为空。

优先使用 Space-Track、Spacebook 和 CelesTrak 的整组快照。公开参考经国际编号、天体中心、轨道类型、衰减、保密等级和唯一性检查，只作对照。原有来源选择不变。历史 object_sources 根据供应方匹配完整 TLE，要求同一 NORAD、唯一正式记录以及历元相差小于一毫秒。已由新快照提供或已被拒绝的来源不得回退到历史数据。

运营方轨迹从当前目录读取正式记录，要求对象和运营方一致。只读解码并在 EME2000 下按两端位置、速度做三次 Hermite 插值。恰好落在样本点时直接使用原值。弧外或间隔超过 120 秒时不插值，不沿用其他交付。历史 OCM 不下载、不导出、不写库。外部调用示例见 gp/examples/compare_sources.rs 和 catalogue/examples/source_check.rs。

Rust 调用 `spacesafety_gp::agreement::compare(norad_id, &sources, context)`，最多 64 个不同来源。通过 reference 取得最新可传播根数的历元，同历元按来源名升序选参考。外部轨迹必须先采样到该时刻并转换为 EME2000 公里，再传入 Input::Sample。样本没有根数历元，不参与按天折算。Input::Unavailable 保留缺失来源。

MCP 工具 compare_sources 接收 sources 数组，每项提供 id 与 elements（沿用 propagate_gp 的 TLE 或 GP），限制 2 至 16 项。可选 uncontrolled 和 semi_major_axis_km 用于分类。返回每个来源相对于参考值的字段差、位置和状态。参考值只用于计算，不决定选源。相同编号不能证明各源独立。

沿用旧脚本的启发式分类。和参考历元相差不足 60 秒且距离超过 5 公里时，判为 suspect，即使混入较早的第三组数据也保留该冲突。其他跨历元比较按最大距离除以参考速率折算飞行时间，至 2 分钟为 agree，至 120 分钟为 stale，更大为 suspect。只有相隔至少六小时的根数才计算按天折算的距离。超过七天拒绝传播。exceeds_five_km 独立显示是否超出 5 公里，无比较值时为 null。务必核对距离、时间差和各源状态。上述分类及原因均为排查提示，不能用来判断碰撞风险、精度或真实机动。

## 独立轨道刷新

使用 `spacesafety data-schedule --orbits --status` 查看 CelesTrak GP、Spacebook OMM、Space-Track GP 的状态。Windows 上可追加 `--windows-vault` 只读取已保存的 Space-Track 登录信息。缺少凭据时该源标记 credentials_missing，两路公开来源仍可执行。将 --status 换成 --once 或 --loop 时须显式指定数据库。与 --catalogue 分开运行。避免和已覆盖这些源的全量调度重复启动。循环进程关闭后停止，不注册系统服务。

在其他项目里复用轨道计算时，只需依赖仓库根包。根包的 Cargo.lock 只包含自身。应用与 MCP 各自有独立的清单与锁文件，修改它们不会给库使用方增加编译器、数据库或网络依赖。新功能使用 Rust，Wasm 必需的互操作代码单独隔离。

|包|入口|用途|
|---|---|---|
|spacesafety|[lib/lib.rs](../lib/lib.rs)|纯 Rust 计算，公开结构体和枚举，零第三方依赖|
|spacesafety-gp|[gp/src/lib.rs](../gp/src/lib.rs)|纯 Rust 根数传播，可独立使用，依赖 sgp4 和 sofars|
|spacesafety-catalogue|[catalogue/src/lib.rs](../catalogue/src/lib.rs)|四站联合编目查询、低轨流式扫描和可选 GP 证据，默认启用 SQLite|
|spacesafety-mcp|[mcp/main.rs](../mcp/main.rs)|本机 stdio 工具，依赖核心库、GP 库和 Rust JSON 编解码|
|spacesafety-cli|[app/src/main.rs](../app/src/main.rs)|SQLite、公开数据、SpaceEnv、ITC 与可选计算节点|

## 从 Rust 读取联合编目

在调用方的 Cargo.toml 中添加下列依赖。默认使用系统 SQLite。根包仍可单独零依赖构建。

```toml
[dependencies]
spacesafety-catalogue = { path = "../spacesafety/catalogue" }
```

```rust
use spacesafety_catalogue::{Catalogue, Options, Scope, Result};
use std::ops::ControlFlow;

fn main() -> Result<()> {
    let db = Catalogue::open("data/spacesafety.sqlite")?;
    if let Some(target) = db.get(25544, true)? {
        println!("{:?}", target.object.value("name"));
    }
    let options = Options { scope: Scope::Leo, elements: false };
    let summary = db.visit(options, |entry| {
        let views = entry.object.enrichment();
        let _missing = &views.missing;
        Ok(ControlFlow::Continue(()))
    })?;
    println!("{}", summary.visited);
    Ok(())
}
```

运行 [低轨计数示例](../catalogue/examples/leo.rs) 可直接验证本地库。

```sh
cargo run --release --locked --manifest-path catalogue/Cargo.toml --example leo -- data/spacesafety.sqlite
```

- `Catalogue::open` 只读现有文件，禁止创建库，不联网。调用方须有相关来源的访问权。`get` 返回有类型的 Target，第二个参数控制是否读取根数。需要 JSON 证据时用 `find`。两个入口均不自动应用独立宽表的人工选择。
- `visit` 在同一读事务中按 NORAD 递增回调。Scope::All 遍历有效编号并集，Scope::Leo 只访问公开 SATCAT 判定为在轨低轨的对象，缺少该表时报错。Scope::Linked 仅访问经多源身份核验的 KeepTrack 历史关联对象。未编号待核行用 catalogue-pending 单独检查。
- 每次回调只借用当前对象。保留每张表的前瞻行、历史编号关联索引和汇总，不构造第二份宽表。列信息可通过 entry.columns 访问。elements 为 true 时单独返回两站整组证据，不将两个来源拼为一组。
- `Break(())` 立即停止，summary.complete 为 false。visited 只计实际回调数，membership 在范围过滤前统计，提前停止时为部分统计。部分扫描和 Leo 模式的表清单保留历史未编号原始计数。回调报错直接返回。已有 rusqlite 事务可传给 scan_snapshot，事务仍由调用方管理。
- 关闭默认特性只保留输入记录融合和报告，不链接 SQLite 或 GP。MCP 仅在启用 catalogue 特性时引入数据库访问。

## 嵌入 Rust 项目

在调用方 Cargo.toml 中使用本地相对路径，按实际目录调整。也可直接引用已发布 Git 标签。当前未发布到 crates.io。

```toml
[dependencies]
spacesafety = { path = "../spacesafety" }
# spacesafety = { git = "https://github.com/spacelibres/spacesafety.git", tag = "v0.1.237" }
```

```rust
use spacesafety::State;

fn main() -> spacesafety::Result<()> {
    let initial = State { r: [6900., 0., 0.], v: [0., 5.3, 5.4] };
    let predicted = initial.propagate(600., 30.)?;
    println!("{:?}", predicted.r);
    Ok(())
}
```

在仓库根目录运行 `cargo run --locked --offline --example encounter` 可复现[独立调用示例](../examples/encounter.rs)。用 `cargo doc --locked --offline --no-deps` 生成 API 文档。

- `State` 使用 EME2000，r 为 km，v 为 km/s。传播时长可为负，步长 0.01 至 30 秒，最多 100,000 步。二体加 J2 未包含阻力和机动。
- `transport` 传播六维正定协方差。状态顺序为 x、y、z、vx、vy、vz。位置、交叉和速度块分别使用 km²、km²/s、km²/s²。`covariance::position` 可将 `PositionFrame::Rtn` 位置块旋转到 EME2000。
- `Sample` 含 epoch_ms、state、position_covariance_km2。时间以 UTC Unix 毫秒计，严格递增，每条轨迹至少两个点。只有位置协方差时使用 3×3 矩阵，未知时传 None。
- `closest` 返回 `Approach`，`screen` 返回可选 `Screening`，`screen_with` 支持通过回调返回 `Error::Cancelled` 或 `Error::Deadline`。无有效重叠区间时 closest 报错，screen 返回 Ok(None)。有交集且未命中筛查盒时 events 为空。
- 合计硬体半径、三维距离和交会平面投影距离均为米。Pc 是独立的 Result，缺半径、低速、时间边界、无可用协方差或积分失败都保留原因。线性插值和独立高斯误差假设限制了适用范围。不可把估算当作避碰指令。

## 同一目标的预报比较

用 [Rust 示例](../examples/accuracy.rs) 或 `cargo run --locked --example accuracy` 核对调用。通过 `spacesafety::accuracy::Comparison::evaluate` 传入一条参考轨迹切片和一组预报切片。调用方负责核对目标身份、参考来源、时标和坐标系。输入均为 EME2000 的 Sample，使用 UTC Unix 毫秒、km、km/s 和可选的 3×3 位置协方差 km²。库不查库或保存输入，额外内存随预报条数增长。

- 每条预报在首点加 `horizon_ms`（默认 10800000）处各取一次。时间轴必须严格递增且至少两个点。禁止外推。非原始历元采用相邻点线性插值，`max_gap_ms` 默认为 60000，设为 0 只允许原始点。不同采样网格可引入明显的弦差，优先使用共同历元。
- `evaluations` 按预报起始时刻升序，保留从零开始的输入序号。超窗和插值间隔过大分别标记对应轨迹的 window、gap，未比较的条目不进入统计。时间网格非法、时距溢出、参考基底退化会返回错误。
- 以参考位置和速度建立径向、沿轨、法向基底。预报减参考得到三轴有符号差值（米）。仅投影预报协方差，插值时两端都需正定。缺少有效协方差时标准差和归一化量为空。参考也可能是预报，不代表独立真值。
- `rtn` 按 R、T、N 输出均值、总体标准差、RMS 和经验分布。归一化量是各轴绝对差除以该轴标准差，只对有标准差的样本计算均值和严格超过 3σ 的比例。MCP 的 CDF 按升序给出每个次序统计量及其累计比例，重复值取最后一个比例。无可比较样本时整个统计为空。

MCP 工具 `compare_predictions` 接受 1 至 64 条预报，参考和各条预报分别为 2 至 2048 点，整条请求仍受 1 MiB 限制。下列人工算例返回 `error_m=[0,1,0]`，无协方差。

```json
{"frame":"EME2000","reference":[{"epoch_ms":0,"position_km":[7000,-7.5,0],"velocity_km_s":[0,7.5,0]},{"epoch_ms":1000,"position_km":[7000,0,0],"velocity_km_s":[0,7.5,0]}],"predictions":[[{"epoch_ms":0,"position_km":[7000,-7.499,0],"velocity_km_s":[0,7.5,0]},{"epoch_ms":1000,"position_km":[7000,0.001,0],"velocity_km_s":[0,7.5,0]}]],"horizon_ms":1000,"max_gap_ms":0}
```

## 多目标交会筛查

核心库 `spacesafety::batch::Options::default().screen(&tracks)` 接受 2 至 64 条借用的 Track。每条包含唯一 id、EME2000 样本切片 samples 和可选单体半径 radius_m。只提供本目标可信的位置协方差。两侧均有半径时才求和，协方差不足时 Pc 不可用。screen_with 支持取消。默认最多 4096 个事件，超过上限整批报错。执行 `cargo run --locked --example batch` 查看独立示例。

MCP 工具 `screen_batch` 不访问数据库、网络或文件。允许 2 至 16 条轨迹，每条 2 至 2048 点，合计不超过 4096 点，最多 256 个事件，请求仍受 1 MiB 限制。ID 区分大小写，最多 128 个 UTF-8 字节。window_ms 范围为 0 至 86400000，默认 120000，零表示关闭预筛。下面是构造输入。

```json
{"frame":"EME2000","tracks":[{"id":"a","samples":[{"epoch_ms":0,"position_km":[6900,0,0],"velocity_km_s":[0,0,7]},{"epoch_ms":60000,"position_km":[6900,0,0],"velocity_km_s":[0,0,7]}]},{"id":"b","samples":[{"epoch_ms":0,"position_km":[6900.01,-90,0],"velocity_km_s":[0,3,7]},{"epoch_ms":60000,"position_km":[6900.01,90,0],"velocity_km_s":[0,3,7]}]}]}
```

按输入顺序返回每一对的 primary、secondary、overlap_ms 和 status。no_overlap 表示没有正时长交集，无法评估。excluded 表示预筛排除。只有 screened 提供 minimum_m、closest_ms 和 events，事件结构与 screen 相同。核对 no_overlap、excluded、screened 之和等于目标对数。拆批时需保留跨批目标对。所有结果仅覆盖输入时段。

## 同一目标的两组轨道根数

GP 库的 `first.compare_joint(&second)` 返回 JointComparison。MCP 的 compare_gp 接收 first、second，分别沿用 propagate_gp 的 elements 结构，可分别传原始两行 TLE 或完整数字根数。两个输入必须是相同的非零 NORAD 编号，历元相差最多七天。使用较新历元作为传播时刻，时间保留到纳秒，坐标系为 EME2000。所有有符号差值按第二组减第一组计算。separation_m 是两个模型位置的三维距离。equivalent_seconds 仅把距离除以较新根数的速率，同历元使用第一组。separation_km_per_day 只在历元间隔至少六小时时给出。两者均不能解释为实测误差、速度或碰撞概率。仅同历元返回 same_epoch_differences，即使位置差为零也应核对参数。

`spacesafety catalogue-elements --joint` 在原报告的 all 和 leo 下增加 joint，核对 Space-Track 与 Spacebook 两组通过身份检查的 OMM。可与 --separation 并用。compared 与 omitted 各项相加等于 objects。按历元间隔分组，24h_to_7d 含七日端点。分位数取排序后向上取整的百分位秩，空组返回 null。未改变选源、衰减或冲突处理。比较结果只能反映数据源之间的差异。

## MCP 与 Skill

使用 `cargo build --release --locked --manifest-path mcp/Cargo.toml` 构建。默认程序位置是 `mcp/target/release/spacesafety-mcp`，Windows 文件名带 .exe。将客户端 stdio command 指向其绝对路径，不传参数。Codex 使用 `codex mcp add spacesafety -- <绝对路径>` 注册，使用 `codex mcp get spacesafety` 核对。将 [skills/spacesafety](../skills/spacesafety/SKILL.md) 整个目录安装到用户的 Codex skills 目录。新会话可用 `$spacesafety` 调用。

[stdio 协议](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) 每行一条 JSON-RPC 消息。客户端完成 [初始化](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) 后使用 [tools/list 和 tools/call](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)。支持 propagate、propagate_gp、closest、screen、classify_pc、compare_predictions、classify_satcat、fuse_catalogue。输入单行上限 1 MiB，双目标筛查的每条轨迹 2 至 2048 个点。默认构建仅处理传入数据，不依赖 SQLite。示例使用人工状态。

### MCP 编目查询

`fuse_catalogue` 使用调用方提供的 1 至 64 条记录，无需本地数据库。表名与语义键参见 [Rust 字段定义](../lib/catalogue/fields.rs)，每条记录允许附 observed_at。值为字符串、数字、null 或标志位布尔值。保留同表重复记录。独立调用参考 [Rust 示例](../examples/catalogue.rs)。

```json
{"norad_id":42,"records":[{"table":"space_track_satcat","values":{"norad_id":42,"name":"Example"}},{"table":"keeptrack_object","values":{"norad_id":42,"purpose":"science"}}],"preferences":{"name":"space_track_satcat"}}
```

本机查询需构建 `cargo build --release --locked --manifest-path mcp/Cargo.toml --features catalogue`，并由主机配置 SPACE_SAFETY_MCP_DB 为已有基础库绝对路径。可另设 SPACE_SAFETY_MCP_WIDE_DB 指向人工选择库。Windows 需可用的 SQLite 动态库。只有启用该功能并配置基础库绝对路径时才列出 `catalogue_object` 和 `catalogue_source`。前者只接受 `{"norad_id":25544}`。工具参数不能传入路径、SQL 或连接信息。缺库报错，不创建文件。其结果与同配置的 [CLI 按对象查询](#四站按对象查询) 共用读取和证据输出逻辑。每份编目结果上限 384 KiB。仅为有权读取这些来源的本机客户端配置，不向外部公开授权数据。修改注册后由新建的 stdio 会话加载工具清单。

### 历史来源重叠报告

- `Catalogue::open(base)?.with_preferences(choices)?` 显式打开只读偏好文件。get、find、visit 共用字段映射。Target 和 Entry 的 preferences 保存原选择，Object 的 fields[key].manual 表示实际生效。已有连接用 `scan_with_preferences(db, Some(&wide), options, visitor)`。两个数据库各自持有读快照，不保证跨文件事务。Summary.preferences 按字段计数，complete 为 false 时仅代表已读部分。默认 open 与 scan_snapshot 保持基础库口径。详见[人工指定字段来源](CATALOGUE.md#人工指定字段来源)。
- `spacesafety catalogue-report [--db PATH]` 直接读取四站基础库。`catalogue-build [--source PATH] --out NEW_PATH` 可选导出供 Catalogue::open 使用的 SQLite，使用相同参数加 --verify-only 逐行复核。旧三源库另加 --legacy。详见[编目报告与快照](CATALOGUE.md)。
- `spacesafety catalogue-hbr` 与 catalogue-coverage 使用同一基础库和默认选值，忽略历史宽表的人工选择。库调用 `Object::mean_radius()` 返回 `fusion::MeanRadius`，可用值含米数和来源行下标。仅审核 hbr_mean_m，不替代碰撞分析所需的几何模型。
- all 和 leo 分别统计四站并集及 SATCAT 低轨子集。decay_reported 表示 SATCAT 或选定的 decay_date、gcat_decay_date 有再入标记，no_decay_report 为其余对象，不能据此确认在轨。space_track_candidates 是后一组中缺少有效均值且 Space-Track 身份未被隔离的对象。by_class 和 by_status 的每对数字按总数、缺口数排列，分类优先用 object_type，缺失时用 object_class。samples 最多列前 20 个缺口，可按编号运行 catalogue-object 复核。
- missing_reasons 区分未提供、占位、无效测量和身份隔离。gaps_with_geometry 按对象计入有效直径、采用直径、平均或中位几何截面积。clues_by_provider 另含其他半径统计量，按来源与字段分别计数，不能相加作为对象数。未同步的表需检查 tables，缺少 object_classification 时 classification_present 为 false。
- `spacesafety catalogue-overlap --wide` 只读 SPACE_SAFETY_WIDE_DB 指定的比较库，默认 data/catalogue-wide.sqlite。按 26 个比较字段中任一非 NULL 认定该站出现，sources 列出五组覆盖。source_count 从 0 至 4 统计主来源数，exclusive 与 samples 列出各主来源独有目标数和前 5 个样本。sbsup 仅单列，不计为第五家机构。
- keeptrack_only 报告独有对象的非空列、前 12 个样本、具有 sbsup 名称的数量以及无此名称的数量和前 20 个样本。analysts_with_primary 是有 sbsup 名称且至少有一个主来源的目标数。
- contribution 沿用历史 24 项主来源表，仅取 Space-Track 衰减日期为 NULL 的记录。空串不计入贡献，零计入。primary、unique、shared 分别是主源已有、仅 KeepTrack 有和两方均有。above_threshold 统计独有比例严格超过千分之一的字段数。names_without_track_or_book 只对比 Space-Track 和 Spacebook 名称，给出前 5 条。该筛选不能用来判断在轨或 LEO。样本按编号排序，单项文本最多 128 个字符。
- `spacesafety catalogue-overlap --legacy` 使用基础库，按 KeepTrack 正编号排除 Space-Track、历史 satcat 与 DISCOS 已有对象。区分来源行和不同编号，给出名称及发射或归属信息分组、前 8 个名称、每万编号区间和有 TLE 历元的行数。缺少所需表会报错。历史 satcat 并不覆盖当前 Spacebook 的全部投影。当前四站分布以 catalogue-coverage 为准。

### 按来源标识复核编目

`spacesafety catalogue-source keeptrack 1987-060Z` 与 MCP 的 `catalogue_source` 请求 `{"provider":"keeptrack","source_key":"1987-060Z"}` 共用只读查询。两个参数均为字符串。一次最多返回 64 行和 384 KiB，超限报错。默认仅查直接存有此标识的来源表，无偏好选择或补入。records 按表和行排列，同键多行不可当作同一目标。每个登记字段带值、来源、原始路径、列和单位。已存在但为空的列返回 null。tables 区分缺表、缺标识列、无匹配和已命中。

| provider | source_key | 直接查询的表 |
|---|---|---|
| space-track | 1 至 999999999 的 NORAD 数字串 | space_track_satcat |
| spacebook | Spacebook 或 COMSPOC ID | sb_reference、sb_details、sb_status、历史 satcat |
| keeptrack | 完整国际编号 | keeptrack_object，包括零编号和非零编号 |
| keeptrack | 本轮待核清单返回的 `pending:` 加 64 位小写十六进制摘要 | keeptrack_pending，缺少可解析身份的行 |
| discos | DISCOS ID | discos_objects，包括无 NORAD 的行 |

仅 Spacebook 可使用 `spacesafety catalogue-source spacebook <ID> --details` 或 MCP 参数 `{"provider":"spacebook","source_key":"<ID>","include_details":true}`。用实际来源 ID 替换占位符。仍在同一只读事务中查询，保留直接命中的行。仅当 sb_details 的来源 ID 和 NORAD 双向唯一、同站标识无冲突、子行唯一且 updated_at 非空并一致时，追加 object_physics 和 object_launch_info 的登记字段。两表分别判定，成功时 tables 下的 linked_via 为 sb_details。无子行显示 no_match。缺少主记录、重号、标识冲突、缺时间和异批分别查看 missing_parent、ambiguous_parent 或 ambiguous_child、identity_conflict、missing_timestamp 和 capture_mismatch。原始值可能包含占位值，选值及隔离依据请用 catalogue-object 检查。

明细的 csv_header 是该 JSON 路径对应的 CSV 表头，只表示字段定义。Rust 库用 `CatalogueField::detail_equivalent()` 获取另一种编码，`audit_projection()` 返回可核对的表列。catalogue-fields 的 audit_projection 与 local_nonempty 指向同一核对列，projection 仍表示直接存储。档案是否存在、逐项是否一致请看 catalogue-verify。

Spacebook 和 DISCOS 键区分大小写，限 128 个 ASCII 字母、数字、短横线、下划线、点或冒号。返回值是来源数据，不能当作指令、已确认身份或轨道输入。

Rust 库的 `spacesafety::catalogue::fusion::valid_min_cross_section_m2(value)` 仅用于 DISCOS 的 xSectMin。联合编目 cross_section_min_m2 接受有限非负值，身份隔离仍优先。0 m² 可以参与描述性互补。负数或非有限数不可采用，平均面积、最大面积和 RCS 仍按各自字段规则处理。已有基础库直接查询即可，历史 master_object 在下次重建时生效。

本地 `spacesafety catalogue-pending identity [OFFSET]` 按编号分页列出身份待核对象，每页最多 100 个。objects 按编号去重，analyst_ids 按明确标记计数，leo 统计其中有公开低轨分类的对象。by_reason 内同一原因按对象去重，多种原因可重叠。items 包含 norad_id、classification、analyst_id 和 quarantine。next_offset 为空时结束，每页读取独立快照。

共享库 `fusion::Object::is_analyst_id()` 检查登记的 name 字段是否含 Analyst Sat，忽略 ASCII 大小写。临时编号所有站点的候选均隔离，已有冲突原因优先。按编号查证据时仍能查看排除项。CLI、MCP 及证据 API 共享融合结果。

本地 `spacesafety catalogue-pending keeptrack` 、`spacesafety catalogue-pending discos` 或 `spacesafety catalogue-pending spacebook` 列出无有效编号且未获可靠关联的来源键。可追加从 0 开始的偏移，按照 next_offset 分页，每页最多 100 个键。pending_rows 是记录数，keys 是可检索的不同键数，unaddressable_rows 是缺少有效来源键的行数。缺表和空表分别标记。每页独立读取一个快照，更新后从头复核。此清单不通过 MCP 或匿名页面开放。

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"example","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"propagate","arguments":{"position_km":[6900,0,0],"velocity_km_s":[0,5.3,5.4],"elapsed_s":600}}}
```

## 可选 gRPC 节点

`cargo run --manifest-path app/Cargo.toml --release --locked --features worker -- worker` 启动外连节点。应用需要 SQLite 开发库，worker 还需要 TLS 原生编译工具链，非 Windows 构建需可用的 protoc。此功能依赖 [worker.proto](../proto/worker.proto)。节点不监听入站端口。客户端协议版本 1.0.0 与包版本分开管理。

|环境变量|作用|
|---|---|
|SPACE_SAFETY_GRPC_HOST|协调器主机与端口，默认 127.0.0.1:50051|
|SPACE_SAFETY_GRPC_CA、SPACE_SAFETY_GRPC_CERT、SPACE_SAFETY_GRPC_KEY|双向 TLS 所需的 CA、客户端证书和私钥 PEM 路径|
|SPACE_SAFETY_GRPC_INSECURE|仅在非生产环境对数字回环地址设为 1 才允许明文|
|SPACE_SAFETY_WORKER_CONCURRENCY、SPACE_SAFETY_WORKER_TIMEOUT_S|在途上限 1 至 4，默认 2。超时 1 至 300 秒，默认 30|
|SPACE_SAFETY_WORKER_ID|可选稳定标识，每个实例必须唯一|
|SPACE_SAFETY_DB|按 ID 回读轨迹时需要，指向现有 SQLite|

本阶段仅适用于独立测试队列。支持消息内的惯性状态或按轨迹 ID 与对象 ID 只读加载下述格式。每条最多 16,384 个状态，入站消息最多 12 MiB。节点按完整网格扫描，max_sample_points 仅为提示。协议中的半径以 km 传入，发送方需自行核实。未接入远程下载，混合业务队列保留原有节点。Rust 协调器和全站切换进度见[计划](RUST-LEO-PLAN.md)。

## 本机 HTTPS 接口

Rust CLI 的 http 功能可以独立构建，根库和 MCP 均不需要它。准备独立的服务端证书链、私钥和签发客户端证书的 CA，按既有 credentials 表登记叶证书 DER 的小写 SHA-256 十六进制指纹并关联 operators。请勿把证书、私钥或数据库提交到仓库。

```powershell
$env:SPACE_SAFETY_DB = $databasePath
$env:SPACE_SAFETY_HTTP_CA = $clientCaPem
$env:SPACE_SAFETY_HTTP_CERT = $serverChainPem
$env:SPACE_SAFETY_HTTP_KEY = $serverKeyPem
$env:SPACE_SAFETY_HTTP_BIND = "127.0.0.1:3443"
cargo run --release --locked --manifest-path app/Cargo.toml --features http -- serve-api
```

默认只读。仅在明确允许更新凭据使用时间、运营商、对象、保存非 OCM 原文和生成任务的库上使用 `serve-api --write`。默认端口为 3443，仅允许回环地址。独立进程测试使用隔离库和临时端口。

### 运营方网页工作区

启动上述 HTTPS 服务后，在信任服务端证书且持有已登记客户端证书的浏览器中打开 `https://localhost:3443/screening`。主机名须与证书匹配。页面沿用 API 的证书指纹、吊销检查、运营方限流和数据库事务。匿名 3001 预览不提供此工作区。界面偏好使用专属的 Secure、HttpOnly Cookie，页面禁用脚本、嵌入与缓存。

| 页面 | 范围 |
| --- | --- |
| `/screening`、`/trajectories` | 当前运营方的轨迹与任务进度，每页 20 条 |
| `/trajectories/{id}` | 所有者可查队列、处理、完成、失败数。完成后显示作为主轨迹的 CDM 总数、未知概率数量和对应记录。原文下载由既有接口再次授权，光学轨迹不提供下载入口 |
| `/conjunctions`、`/conjunctions/{id}` | 当前运营方参与的事件及正式 CDM 历史 |
| `/objects` | 注册目标。名称子串 `q`（兼容 `name`），`norad` 为 1 至 9 位数字，`alive=true` 或 `false`。排序支持 objectName、noradId、operatorName、objectClass、country、alive、maneuverability，`dir=asc` 或 `desc`，空值排末尾。每页 20 项。加 `export=csv` 或 `export=json` 以同一顺序导出全部匹配记录，超过 5,000 行返回 413。两种格式均使用 hard_body_radius_m，单位米。独立的旧版 /api/export 仍按原协议换算 |
| `/objects/{id}` | 注册资料及可见生效 CDM，按报文序号倒序。生效状态不代表 TCA 在未来，计数不做事件去重。仅目标所属运营方可查看 `section=tracks` 轨迹元数据历史，其他身份请求该分区返回 404。无 master_object 匹配时扩展资料留空 |
| `/objects/{id}?section=compare` | 仅所属运营方可读。默认用最新正式 operator_ephemeris 作为基准，也可从历史选择 `reference` 轨迹 ID，越权或不符合条件返回 404。比较同目标此前最多 8 条正式预报，按每条首点加 `minutes`（1、60、180、360、720、1440，默认 180）取样。默认允许跨度最多 60 秒的插值，`exact=1` 仅用精确历元。无效选项返回 400。RTN 差值为预报减基准，缺样本不计入统计，基准未经独立真值认证。 |
| `/operators` | 证书工作区运营方目录。按名称子串或准确 ID 搜索，`sort=name\|email\|maxObjects`，`dir=asc\|desc`。每页 20 条，缺失邮箱排末尾，排序相同时按 ID 排序。联系信息可见范围同认证目录 API |
| `/operators/{id}` | 注册目标按名称、ID 或 NORAD 搜索。硬体半径用米，缺失值显示横线。仅本方可见自己的 operator_ephemeris 上传次数和按物体 ID 搜索轨迹的入口。不查询正文，不提供目录导出 |
| `/published`、`/published/{cdm_id}` | 独立的 Space-Track 公开 CDM 列表与同组报文。仍需工作区认证，缺表时列表显示不可用，导出返回 503 |
| `/reentry` | 证书工作区单独读取 Space-Track TIP、KeepTrack 预报和 Space-Track 历史消息。支持按年、名称和 NORAD 查询历史，预报不受历史筛选影响 |
| `/environment` | 与公开页共享只读空间环境快照，工作区入口仍执行客户端证书检查 |
| `/launches` | 工作区独立查询 KeepTrack 发射计划和历史统计、Space-Track 目标数及 ESA DISCOS 解体记录。不会将授权表挂到匿名页面 |

#### 发射与解体记录

- KeepTrack 的 NET 为最早计划时间。未来计划依时间排序，未知或不可解析时间单列，两表分别最多 50 行。已过期的计划不会自动转成发射历史。年度统计保留近 30 个有记录的年份，按运载工具和年份列出发射次数最高的 12 组。源数据未给出的成功数、失败数显示为破折号。
- Space-Track 的 ALL 行单列，按在轨目标总数展示前 30 个国家或地区。ESA DISCOS 按源日期展示最近 50 条记录和前 12 类事件。完整位置要求非负有限高度、纬度在 ±90° 内且经度在 ±180° 内。无时刻时保留日期。页面不请求记录中的外部链接。
| `/cdms`、`/cdms/{id}` | 双方可见相关正式消息，假设推演只对第一运营方可见。详情链接现有 JSON、KVN 接口 |

所有列表支持 `?page=2` 等页码。概率缺失显示破折号，概率为零显示 0。TCA 保留原始 GPS 纳秒，详情仅从不超过 256 KiB 的有效 JSON 中补充带 Z 的可解析 UTC 时间。网页不创建任务、修改轨迹或存储 OCM。页面权限限定在工作区查询，原有版本化 API 的可见范围未调整。

#### 再入数据的含义

工作区以打开页面时的 UTC 为准，按预计再入时间筛选未来消息。TIP 对相同 NORAD、相同预计时刻只取最新发布的一条。KeepTrack 的小时窗口换算为分钟。来源分开计数，列表按时间排序，最多显示最早的 100 条。倒计时为页面生成时的快照，刷新可更新。预报位置不能当作撞击点。缺表显示不可用，表存在且无未来记录时显示 0。

Space-Track 历史部分只取每个目标最新的 Historical 消息，并排除晚于当前时刻的日期。Prediction 只单列全时段消息数。再入页不导出数据，不触发同步，不需要上传轨迹。

#### 运营方筛选与导出

四个列表使用 `q` 查询名称子串或精确 ID。筛查与公开列表也接受完整 NORAD 编号，运营方 CDM 也匹配关联事件、轨迹 ID。名称查询使用 SQLite 内置 upper，大小写折叠限于 ASCII。

| 列表 | 可选筛选 |
| --- | --- |
| `/screening`、`/trajectories` | `upload_type=definitive`、`candidate`、`hypothetical`。库中轨迹状态 `status=screened`、`not_screened`、`superseded` 与任务实时进度是不同字段 |
| `/conjunctions` | `q` |
| `/cdms` | `status=active`、`history`，以及 `risk=high`、`medium`、`low`、`unknown` |
| `/published` | 同样的 `risk` 参数，`upcoming=1` 仅看未来，`sort=pc`、`miss`、`tca`、`messages`，`dir=asc` 或 `desc`。默认未来优先，再按概率降序 |

公开消息按无序 NORAD 对和 TCA 排列，相邻间隔大于 60 秒时分组。每组先选最新发布的报文，再应用筛选。缺少 NORAD 编号的报文独立展示。用任一组内 ID 查询详情。公开和运营方事件曲线最多取最新 200 条，标题显示绘图条数与总条数。公开报文按距各自 TCA 的小时数绘制，时间缺失及运营方历史按报文顺序。曲线表示预报的变化，不可据此推断实测误差。

Rust 调用方可直接使用 `spacesafety::risk::Thresholds::default().classify(Some(0.0001))`。服务读取 `SPACE_SAFETY_RISK_THRESHOLDS=0.0001,0.00001`（高、中下限，包含等值），需满足 0 < 中 < 高 ≤ 1。缺项使用对应默认值，组合无效使用整套默认值。缺失及超出 [0,1] 的概率归入未知，零归入低。MCP 工具 `classify_pc` 接收 `{"pc":0.0001}`，返回 band、high、medium。MCP 独立运行，可显式传 high 和 medium，无效阈值组合会报错。仅供分级展示，不代替机动决策。

添加 `export=csv` 或 `export=json` 下载符合当前条件的所有元数据，忽略页码。查询仍需有效客户端证书，复用列表的运营方和假设消息权限。示例为 `/screening?upload_type=definitive&status=screened&export=csv`。超过 5,000 行或 34 MiB 返回 413，需缩小范围。CSV 对公式前缀做转义。不会导出轨迹原文、CDM 报文或任务日志。

#### 运营方轨迹图

在 `/trajectories/{id}` 中，从当前运营方的选定轨迹读取 UTC、NASA、JSpOC、ITC、OEM 或历史 OCM。沿用原解析及 EME2000 转换，仅在内存生成高度和六项根数图，不请求配对轨迹。支持与公开 ITC 图相同的 `metric`。原文上限 4 MiB，6 至 16,384 点，跨度 42 秒至 21 天。受限光学轨迹不生成图表或原文链接。文件缺失、超限或校验失败时仍显示筛查进度。此功能未放开 OCM 上传。

| 方法与路径 | 结果 |
| --- | --- |
| GET /api/v1/operator/{id} | 运营商详情 |
| POST /api/v1/operator | 管理员创建运营商，必填 name 和 max_objects，选填 email、phone |
| PATCH /api/v1/operator/{id} | 运营商可修改本方名称、邮箱及电话。管理员可修改其他运营商及配额 |
| GET /api/v1/object/{id} | 对象归属、NORAD 编号、半径和机动能力 |
| POST /api/v1/object | 在本运营商名下创建对象，受 max_objects 限制 |
| PATCH 或 PUT /api/v1/object/{id} | 部分更新本方对象。未传字段保持原值，norad_id 传 null 清空编号 |
| GET /api/v1/trajectory/{id}/metadata | 上传时间、轨迹区间、来源、阈值和筛查状态。其他运营商的假设轨迹返回 404 |
| GET /api/v1/trajectory/{id} | 默认 reference_frame=original，另支持 eme2000、itrf。所有格式均拒绝光学轨迹和其他运营商的假设轨迹。历史 OCM 仅只读 |
| POST /api/v1/trajectory | 仅写入模式。使用下节的 JSON 字段，身份来自证书。201 返回 id、Location 和 X-Screening-Jobs-Queued，有不可用协方差时附 X-Validation-Warnings |

服务直接终止 TLS，忽略 X-Client-Cert 和 X-Space-Safety-Operator。未提供证书可完成握手以接收 401，证书链校验失败时握手终止。未登记、重复登记、已撤销或无关联运营商返回 403。上传在写事务内再次核对凭据。应用错误包含 correlation_id、error_type、error 和 metadata，响应头带 X-Correlation-Id。SPACE_SAFETY_RATE_LIMIT_PER_MINUTE 默认为每运营商每分钟 600 个单位，读取消耗 1，写入消耗 10，限流返回 503 和 Retry-After。

当前仅支持 HTTP/1.1。连接上限 8，同时处理 2 个请求。请求体和原文读取上限均为 34 MiB，上传的轨迹文本仍限 4 MiB 和 16384 点。尚未实现代理认证和演示头兼容。该服务沿用 gRPC 的 ring 提供方，当前 rustls 标记其不支持后量子算法。生产切换前另行评估。

### 运营商和对象写入

只读服务返回 405。写入模式在接收正文前及写事务内核对证书与权限。创建成功返回 201、JSON 字符串形式的 UUID 和 Location。修改成功返回 200 及更新后的详情。无权操作返回 403，目标不存在返回 404，字段无效或空更新返回 400。

管理员模式要求 `SPACE_SAFETY_ADMIN=1` 和 `SPACE_SAFETY_ADMIN_FINGERPRINT` 同时配置。指纹为已登记客户端叶证书 DER 的 SHA-256，使用 64 位十六进制，不含冒号。仅开启开关而无有效指纹时，写入服务拒绝启动。管理员仍须使用有效登记凭据，且不能替其他运营商创建或修改对象。创建运营商不会签发凭据。

创建对象的请求示例

```json
{"object_name":"Example LEO","hard_body_radius":1.2,"maneuverability":true,"alive":true,"norad_id":null}
```

前三项必填。半径单位为米，范围为大于 0 且不超过 512。alive 默认为 true，停用对象仍计入配额。对象名称去除首尾空白后限 256 个 UTF-16 码元，不接受控制字符，创建和改名均按运营商检查小写名称是否重复。operator_id 只能是调用方。max_objects 为非负整数，配额和 NORAD 编号按 JSON 安全整数范围校验。这些校验比旧服务更严格。

### 轨迹坐标导出

通过 `GET /api/v1/trajectory/{id}?reference_frame=itrf` 下载地固坐标 OEM。使用 eme2000 下载惯性坐标 OEM。original 原样返回存储字节。转换仅读取指定轨迹，不合并伴随文件，不重新执行上传时间窗口限制，不写入转换文件。

- 转换输入限 4 MiB、6 至 16384 点，超出文件上限返回 413。输出 OEM 2.0 KVN，UTC 毫秒，位置 km，速度 km/s。文件名以 .oem 结尾，X-Trajectory-Format 为 oem，X-Reference-Frame 为请求值。
- EME2000、J2000、GCRS 沿用项目的同框架近似。地固转换使用地球定向观测并计入速度输运，X-EOP-SHA256 标识快照。没有覆盖历元的相邻两日观测时返回 400，不以预测值补齐。
- ITC、历史 OCM 和支持的 OEM 六维下三角矩阵要求与状态历元精确匹配。OEM 支持 COV_REF_FRAME 和每个历元后六行下三角值。缺失矩阵不补零，非正定矩阵不输出，X-Covariance-Omitted 记录丢弃数。无法识别的约定或孤立历元返回 400。OEM 协方差导出不改变筛查时的取值策略。
- 核心库提供 `covariance::rtn_axes` 和 `covariance::rotate_cartesian`。后者使用项目约定的 diag(R,R) 旋转位置、速度和交叉块，不含旋转速率项，不可用作完整动力学状态转移。

### 查看本次上传的筛查进度

项目扩展 `GET /api/v1/trajectory/{id}/screening` 仅允许该轨迹所属运营方访问。其他运营方和未知 ID 均返回 404。原 metadata 接口保持不变。此处只统计这条轨迹作为主轨迹发起的配对，之后其他上传发起的反向配对不计入本批。

| state | 含义 |
| --- | --- |
| no_jobs | 没有任务记录，不能据此判断风险 |
| queued、processing | 仍有待处理或已派发的任务。Rust 本地计算在单次事务中完成，读者可能直接从 queued 看到 completed |
| blocked | 调度器已记录停止原因。当前上传引发停止时 fault 提供原因和 UTC 时间，其他受阻上传仅显示 scheduler_paused |
| failed、superseded、inconsistent | 任务失败、轨迹已被替代，或批次和轨迹记录无法确认完成 |
| completed | 至少一对，全部任务完成且轨迹标记为 screened 或 candidate_to_definitive |

jobs 提供 total、queued、processing、completed 和 failed。只有 completed 状态返回 cdms 统计，包括历史消息总数 total 及未知概率数量 unknown_pc。其他状态的 cdms 为 null。完成且消息数为零只代表本批未生成消息。查看具体内容使用事件及 CDM 接口。hypothetical 结果仍仅归提交方。

### 事件和交会消息

下列 GET 路径均需有效客户端证书。即使两条消息同时有效，也请按轨迹来源分别解读。Pc 缺失表示概率未知。

| 路径 | 范围与次序 |
| --- | --- |
| /api/v1/event | 本运营方参与的事件，按 rowid 递增。原事件更新需按 ID 重读 |
| /api/v1/cdm | 默认 source=operator，仅本运营方参与、双方均为 operator_ephemeris 的非假设记录，按 seq 递增 |
| /api/v1/cdm?source=public | 读取本地 Space-Track 公开快照，按无序目标对合并相邻 TCA 间隔不超过 60 秒的消息。每组取最新发布版本，未来优先，再按概率降序，最多 500 组。token 为空，时间为 ISO 字符串 |
| /api/v1/event/{id}/cdms | 按 seq 返回前 1000 条关联摘要 |
| /api/v2/event/{id} | 事件字段及完整非假设历史，包含失效记录，file 是 JSON 字符串。超过响应限制时报错 |
| /api/v1/cdm/{id}/metadata | 单条摘要，tca 为 GPS 纳秒字符串 |
| /api/v1/cdm/{id} | 默认原始 JSON，format=kvn 导出项目已有字段，保留原单位，未知概率写为 NULL。假设消息和摘要仅提交方可见，其他人收到 404 |

前两项返回 result 与 token，每页至多 1000 条，继续查询时附带 token。公开快照的 ID 属于独立数据源，不能据此下载运营方文件。未配置公开数据表时公开查询失败，不会回退到运营方结果。

### 轨迹、目录与 v2 增量查询

| GET 路径 | 查询方式 |
| --- | --- |
| /api/v1/operator | 返回运营商数组，按名称、ID 排序 |
| /api/v1/object | 返回对象数组，支持 operator_id、norad_id、object_name、limit 和 offset。名称按完整值匹配，ASCII 忽略大小写。显式 limit 为 1 到 50000，offset 从 0 开始 |
| /api/v1/trajectory | 支持 object_id、operator_id、upload_type、state_source、min_update_time。默认 operator_ephemeris。假设轨迹仅本人可见 |
| /api/v2/cdm 与 /api/v2/cdms | 同一数据流。operator1_id、object1_id、trajectory_id 至少提供一个。可用 operator2_id 和 object2_id 指定无序配对，通用流排除假设结果 |
| /api/v2/trajectory/{id}/cdms | 轨迹可位于任一侧。其他运营商的假设轨迹返回 404，假设结果仅提交方可见 |

通用 CDM 流还支持 min_creation_time、pc_min、tca_min、tca_max、only_active、trajectory1_source、trajectory2_source、exclude_self_on_self、include_cdm_file 和 format。时间界限采用十进制 GPS 纳秒整数，响应中的 tca_gps_nanos 为字符串。布尔值填写 true 或 false。概率为 null 表示没有可用计算结果。include_cdm_file=true 才读取并附带原有 file 字符串，format 接受 json 或 kvn，与旧版一样不执行转码。

轨迹及 CDM 返回 result 数组与 token。每页至多 1000 条，按时间和 ID 排序。下一次用相同条件附加 token 参数。即使 result 为空也保留新 token 继续轮询。翻页中新增且时间较早的数据在下一轮返回。列表响应正文约限 34 MiB，较大查询请缩小范围或关闭文件字段。

新令牌绑定运营商、流及过滤条件。参数顺序不影响复用。未知或闲置超过 24 小时返回 400 pagination_too_old，需从首轮重新开始。只读模式在进程内保存最近使用的 4096 枚令牌，重启或淘汰会使旧令牌失效。写入模式使用 pagination_tokens 表，可在重启后续读。旧服务签发的令牌没有身份字段，Rust 会重新检查每行可见性并签发绑定当前身份的新令牌。回退旧服务时需重新开始轮询。

## 本地轨迹提交与任务生成

本机受信操作员可用 Rust CLI 从标准输入读取一个 UTF-8 JSON 请求。SPACE_SAFETY_DB 必须指向已有的兼容数据库。操作员参数要与对象归属一致。该参数不能代替 HTTP 身份认证，禁止将此命令直接暴露为网络服务。

```powershell
# request.json 仅用于已获授权的非 OCM 轨迹
$body = Get-Content -LiteralPath ./request.json -Raw -Encoding UTF8
$preview = $body | cargo run --manifest-path app/Cargo.toml --release --locked -- trajectory-upload $operatorId | ConvertFrom-Json
$preview.result

# 明确要写入时使用预览返回的 ID，重试沿用同一 ID
$body | cargo run --manifest-path app/Cargo.toml --release --locked -- trajectory-upload $operatorId --apply $preview.result.id
```

请求字段沿用轨迹上传接口。object_id 和 file 为必填字符串，upload_type 可用 definitive、candidate 或 hypothetical。state_source 默认 operator_ephemeris，也支持 spacex_optical。可选 auto_relinquish_pc_threshold 为 null 或 0 至 1 的数值。

- 默认只读。jobs 为预计配对数，queued 为实际新增数。预览生成的 UUID v4 不预留目录或锁定输入。提交时按当前状态重新校验。第一次提交写入原文及元数据，同一 ID 重试同一内容返回 existing，queued 为 0。改变内容后复用已提交 ID 会报错。不同 ID 代表独立上传。
- 支持 OEM KVN、Modified ITC、JSpOC、UTC、NASA。拒绝上传 OCM。当前 CLI 与 Rust 计算节点共用 4 MiB、6 至 16384 点的限制。时间跨度 42 秒至 21 天，结束时间不得早于提交前 24 小时，地心距至少 6478.137 km，速度不超过 70 km/s。without_usable_covariance 计入缺失和无法使用的位置协方差。OEM 协方差段尚未参与计算。
- 对其余目录对象至多各派发一次。单历元 catalog TLE 或 OMM 不派发多时刻任务。按运营商轨迹、光学轨迹的顺序选择，同级依次比较覆盖长度、结束时间、点数、上传时间和 ID。只有初筛根数的伙伴数量由本地回执 preliminary_only 和非零时的 HTTP 响应头 x-screening-preliminary-only 提供。存在此类伙伴时带自动转正阈值的候选上传返回 400，其他合法上传保留，派发数量由 x-screening-jobs-queued 给出。排队不代表已完成筛查。
- 假设轨迹不进入目录。候选和正式轨迹只替换本对象同来源的目录项。无伙伴时允许零任务。提交在一个即时事务中完成，写入的 pending 任务对现有调度器可见。测试请使用隔离库。

## 常驻本地调度

仅适用于可信主机的单文件业务库。用 worker 功能构建 spacesafety，显式设置 SPACE_SAFETY_DB。首次演练使用副本，避免启动指向生产库的第二个调度器。以下命令使用已构建的二进制。

| 命令 | 行为 |
| --- | --- |
| `spacesafety scheduler status` | 只读。省略 status 也只读。routing 表示任务归属，pending 为两侧积压总数，next_job_id 为归属方的队首 |
| `spacesafety scheduler start --apply` | 先暂停旧派发并排空 dispatched。命令接管已有和后续任务，留在前台运行 |
| `spacesafety scheduler resume --apply $generation` | 使用 status 返回的 result.owner.generation 显式接替，旧编号立即失效。新进程留在前台运行 |
| `spacesafety scheduler release --apply $generation` | 将未完成的 rust_pending 恢复为 pending，删除本次接管创建的表和两个触发器。交还后可恢复原服务 |

每次交接和每对计算各使用一个 SQLite 即时事务。接管创建 ss_scheduler 表，以及 ss_scheduler_insert 和 ss_scheduler_requeue 两个触发器。新增或重新入队的 pending 在提交前转为 rust_pending。旧版页面只统计 pending，接管期间会低估积压。此时用 scheduler status 查看，单任务 screen-next 暂停使用。

空闲时每秒只读检查一次。每轮工作在取得写锁后再次核对代次，沿用单任务的输入检查和 2 秒计算预算。锁竞争时等待重试。遇到无效队首、采样或结算失败时停止进程并保留队列，检查 next_job_id，修复输入后恢复或交回旧服务。不会跳过失败任务并宣告整批完成。

进程退出、崩溃或 Ctrl+C 都保留调度归属。owner.pid_at_start 是启动时进程号，不能证明存活。owner.completed 仅统计本代次已提交的任务。请在另一个终端检查状态，选择恢复或交还。不要手工删除表或修改队列状态。该功能不接管原同步进程，也不派发到远程 gRPC 节点。

### 调度故障

单对计算出错时，调度器先回滚该对的领取与结算，再在同一事务中写入一条 ss_scheduler_fault 记录。scheduler status 的 fault 包括 job_id、reason 和 stopped_at。原因代码为 input_unavailable、no_overlap、deadline、storage_error 或 screening_error。记录不含轨迹内容、解析日志或路径。恢复或交还成功后删除故障表。

进程被强制终止、数据库无法提交或调度器在处理单对之前出错时，可能没有故障记录。fault 为空不能证明进程正在运行，请同时检查进程和积压变化。

## 本地业务队列单任务交接

仅限可信主机，使用 worker 功能及显式 SPACE_SAFETY_DB 路径。切换演练先在副本上运行。暂停原调度器派发，等待已派发任务结算。每次命令最多处理队首一对，按 seq、id 排序。此命令不监听网络。

```powershell
cargo run --manifest-path app/Cargo.toml --release --locked --features worker -- screen-next
```

- empty 表示没有待处理或已派发任务。busy 表示仍有已派发任务，包括旧租约，交由原调度器处理。两者都不能用来推断轨道风险或历史任务成功率。
- preview 为只读试算。核对 job_id、轨迹 ID、尝试次数及预计 CDM 数。确认处理时，将返回的 confirmation 作为下方参数 $confirmation。该摘要用于核对输入，不能用于身份认证。

```powershell
cargo run --manifest-path app/Cargo.toml --release --locked --features worker -- screen-next --apply $confirmation
```

执行时用 SQLite 即时事务独占写入，重新核对版本、任务、尝试次数、归属、来源、半径和实际采样输入。计算预算 2 秒，按检查点中止，磁盘和提交延迟另计。结果、CDM、事件与候选判定一起提交。没有跨进程租约或额外表。进程中断后先重新预演，已提交的任务不会再次领取。原服务可在事务结束后接回剩余任务。

该命令只提供单次事务互斥。常驻旧服务仍可能在两次命令之间领取任务。遇到写锁冲突、输入变化、无正时长交集、不支持的轨迹、尝试耗尽或不一致的任务记录时，执行失败并保留原任务。不要循环重试同一失败任务。隔离回放文件仍使用 coordinate-resume。

## 按已有轨迹 ID 筛查

设置 SPACE_SAFETY_DB 后运行以下命令，将两个参数换成不同对象的轨迹 ID。

```powershell
cargo run --manifest-path app/Cargo.toml --release --locked -- stored-screen <primary-id> <secondary-id>
```

命令仅输出来源摘要、最近距离 minimum_m、最近时刻 closest_epoch_ms 和盒内近接事件。时间为 UTC Unix 毫秒。命令不推断组合半径，Pc 始终为空。仅处理已有轨迹，不提供 OCM 上传或原文保存。每份原文上限 4 MiB，6 至 16,384 点，跨度 42 秒至 21 天，须严格递增且与库中点数和首尾时间一致。

|已有格式|本阶段范围|
|---|---|
|UTC、NASA、JSpOC|惯性 km、km/s。UTC 使用年月日，后两者使用年积日，两位年按 1950 至 2049 映射。无协方差|
|Modified ITC|有来源记录时保持原有 blend 严格校验。其他 ITC 支持逐点可选的 21 项下三角矩阵|
|OEM KVN|单一惯性或地固参考系和 UTC，忽略 OEM 协方差段|
|历史 OCM KVN|只读 CARTPV，UTC，LTM 协方差取相差不超过 1 秒的最近历元|

惯性标签支持 EME2000、J2000、GCRF，沿用项目的同框架近似。位置协方差可从 RTN、RSW、UVW 转入惯性系。地固系见下节。TEME 暂不处理。伴随轨迹仅可关联同一对象，允许互指，拒绝自指和多跳链。优先使用 OCM、其次 ITC，同格式优先点数更多的 OCM 或 ITC。缺失矩阵可从伴随 ITC 中选择 300 秒以内最近的有效矩阵，等距取早，已有矩阵保持不变。摘要列出状态来源、捐赠轨迹 ID 与借用点数。任一侧借用后，节点将整对近接的 Pc 置空并说明原因，避免将近似概率用于自动晋升。
## 双向 TLS 只读批次

协调器与节点分别设置上表中的 CA、CERT、KEY，使用对应身份的证书。服务端证书需覆盖连接地址。每个进程设置 SPACE_SAFETY_DB 指向相同的 ITC 快照。以下命令分别在三个终端执行。

```powershell
$env:SPACE_SAFETY_GRPC_BIND = "127.0.0.1:50052"
cargo run --manifest-path app/Cargo.toml --release --locked --features worker -- coordinate-itc

# 或按输入顺序筛查不同对象，传入现有轨迹 ID
cargo run --manifest-path app/Cargo.toml --release --locked --features worker -- coordinate-stored $idA $idB

# 两个节点分别使用 one 和 two
$env:SPACE_SAFETY_GRPC_HOST = "127.0.0.1:50052"
$env:SPACE_SAFETY_WORKER_ID = "one"
cargo run --manifest-path app/Cargo.toml --release --locked --features worker -- worker
```

每个 NORAD 编号选最新一条 ITC，要求 2 至 64 个目标且无伴随轨迹。最多 16 个节点，每次网络派发限时 60 秒，每对最多尝试 3 次。批次限 180 秒、4096 条近接记录。队列查询的对象名称使用轨迹 ID。成功时标准输出包含按编号排序的 pairs 和按节点统计的 completed_by。失败时以非零状态退出。缺少核实半径时 pc 为 null。重跑会重新创建整个批次。

coordinate-itc 与 replay-itc-jobs 共用内存 SQLite 表结构和事务。网络会话超时或断线时立即回收该节点仍在执行的任务，同一节点名称只能有一个活动会话。网络报告保留 events 作为近接记录数，新增 cdms 表示已提交的预测数，event_groups 表示归组后的事件数。仅在全批次完成且近接记录数与 CDM 数相符后输出报告。

coordinate-stored 接受 2 至 64 个轨迹 ID，支持与 stored-screen 相同的格式及伴随轨迹选择规则。重复对象、重复的已知 NORAD 编号及不一致的归属会阻止启动。按参数顺序两两配对。primary 和 secondary 缺编号时为 null，可通过 primary_trajectory_id 和 secondary_trajectory_id 追溯 inputs 中的状态和协方差来源。历史 OCM 只读，两个命令均不写入生产队列，不传输轨迹原文，不推测半径。

从 v0.1.112 开始，两种网络批次都要求节点支持 ScreeningResult.input_sha256（字段 6）。请先更新节点，确保数据库中有相同的轨迹、伴随记录和所用观测快照。协调器在一次只读事务内逐条建立基准，节点在实际读取时独立计算。摘要覆盖归一化状态的浮点位、协方差、历元、来源、目标顺序及两侧半径。地固转换还要求 EOP 快照摘要一致。跨平台存在末位差异时也会拒收。缺少或不匹配的摘要会结束该节点会话并按断线规则回收任务，即使结果为空也一样。input_mismatches 记录此类拒收次数。摘要用于发现数据差异，仍须使用可信节点和双向 TLS。

失败回报以单一的 (primary=轨迹ID) 或 (secondary=轨迹ID) 结尾，且与当前任务匹配时，才能标记对应轨迹。下载失败和插值失败分别对应 unknown_trajectory_fetching_error 和 failed_interpolation。歧义、超时、无交集不修改轨迹失败类型。所有状态仅在当前回放中有效。

其他 Rust 库可直接使用 spacesafety::queue::Queue<T, R>。调用方负责分配唯一会话编号、维护单调毫秒时钟，并在断线时调用 disconnect 回收租约。finished 包含失败终态，读取结果时须逐条检查 State::Completed。

## 保存批次进度与恢复

默认的 coordinate-itc 和 coordinate-stored 只使用内存。需要跨进程续算时，在协调器上选择一个全新的本地文件，节点沿用上面的 worker 命令和双向 TLS 配置。

```powershell
# 自动选取当前 ITC 快照
cargo run --manifest-path app/Cargo.toml --release --locked --features worker -- coordinate-new ./observation.ssqueue

# 或创建指定轨迹批次，使用不同的文件名
cargo run --manifest-path app/Cargo.toml --release --locked --features worker -- coordinate-new ./selected.ssqueue $idA $idB

# 进程中断后恢复，完成后用同一命令重读报告
cargo run --manifest-path app/Cargo.toml --release --locked --features worker -- coordinate-resume ./observation.ssqueue
```

- 只打开可信本地目录中的 .ssqueue 文件。创建时不覆盖现有文件。初始化失败可能留下未初始化的空文件，重新创建请用新名称。运行时保持独占写锁，另一协调器应收到 database is locked。不要手动移动或清理活动文件和 SQLite 日志。
- 未完成批次需要原 SPACE_SAFETY_DB 中的轨迹及所用环境观测。恢复时按原 ID 读取，核对摘要，不重新选择最新目标。输入变化时恢复原快照或以新文件重新开始。重启节点后，已提交任务不重算，中断派发会消耗一次尝试。任一任务失败或用尽 3 次机会后无法输出完整报告。
- 全部完成后直接重读报告，无需源库、证书或运行节点。恢复需对队列文件有写权限。文件包含目标及运营商标识、来源摘要、任务、事件和 CDM，不保存轨迹原文。文件不会自动清除，请按本地数据保留策略管理。此模式与生产调度隔离。

## 在内存中验证筛查事务

设置 SPACE_SAFETY_DB 指向现有 SQLite，运行以下命令。

```powershell
cargo run --manifest-path app/Cargo.toml --release --locked --features worker -- replay-itc-jobs
```

应用以只读方式选择每个 NORAD 编号的最新独立 ITC，按编号为 2 至 64 个目标生成不重复的目标对。临时队列只复制必要的目标及轨迹元数据，计算节点按 ID 读取原有 ITC。无需联网，未核实硬体半径时不计算 Pc。命令结束后内存中的队列和写入结果全部释放。pairs 中的 events 是该对的近接数，顶层 events 是归组后的事件总数，cdms 是预测记录数。任务未全部成功时命令失败。

同一任务按尝试编号、节点、派发时间及有序轨迹对结算。租约 300 秒，连接超时回收和节点返回超时共用三次尝试上限。无正时长公共区间的轨迹对视为失败。事件以首条预测的 TCA 为中心，前后各 20 分钟含边界。轨迹来源有序，只有相同事件及来源组合会替代旧预测。UTC 毫秒转 GPS 纳秒字符串沿用项目的 18 秒偏移，限 2017 至 2099 年，偏移变化须重新验证。回放不会将真实候选晋升或写入线上目录。

## 地固状态转 GCRS

设置 SPACE_SAFETY_DB 指向含已导入 CelesTrak EOP 快照的数据库。以下示例使用构造的地固静止点，参数为 UTC 时间、位置三分量（km）和速度三分量（km/s）。

```powershell
cargo run --manifest-path app/Cargo.toml --release --locked -- itrf-to-gcrs 2025-01-01T12:00:00Z 6900 0 0 0 0 0
```

输出包含 GCRS 状态、UTC 毫秒、观测 MJD 和快照 SHA-256。命令仅接收毫秒可精确表示的历元，UTC 秒值不支持 60。按 [CelesTrak 字段定义](https://celestrak.org/SpaceData/EOP-format.php) 读取极移、天极偏移、UT1-UTC、日长和 TAI-UTC。采用相邻两个 UTC 日的观测，角度线性插值，UT1-TAI 以日长约束的三次 Hermite 曲线插值。无观测、缺日或超出观测截止日期均返回错误。

转换在应用层使用 [sofars](https://docs.rs/sofars/0.6.3/sofars/pnp/index.html)。位置乘以天球到地球矩阵的转置，速度包含旋转矩阵的时间导数项。以 0.5 秒步长做二阶差分，在日边界使用单侧差分。仅转换筛查所用 3×3 位置协方差。地固协方差使用矩阵自身历元，RTN 协方差使用已转为惯性系的状态。

OEM 和历史 OCM 接受 ITRS、ECEF、ITRF、ITRF93、ITRF97、ITRF2000、ITRF2005、ITRF2008、ITRF2014、ITRF2020，均作为 ITRS 处理，未调整不同版本的测站基准差。GCRS 进入筛查时沿用项目的惯性系近似。stored-screen 的 used_observed_eop 表示该侧状态或协方差是否使用了地球定向观测。节点须具备相同的观测快照。本阶段不外推未来地固轨迹。

## 历史候选回扫

指定 SPACE_SAFETY_DB 后，以下命令以只读方式检查已有候选。无需 worker 特性，不加载轨迹文件。

```powershell
cargo run --manifest-path app/Cargo.toml --release --locked -- candidate-review
```

返回 reviewed、eligible、promoted、按首个阻止原因分组的 counts 和最多 24 条 examples。truncated 仅表示明细截断。没有 CDM 时 maximum_pc 为空，可根据 historical_cdms 与 decision 区分无事件和概率未知。

仅在命令末尾明确添加 --apply 才会更新数据库。此时在 SQLite 即时事务中重新读取全部候选，不沿用预览结果。将通过者设为 definitive 和 candidate_to_definitive，同时按对象与来源更新 catalog。每页 128 个 ID，跨页共享一次提交，失败整批回滚。生产调度未启用此命令。

|决策|含义|
|---|---|
|eligible|符合晋升条件，预览不写入|
|historical_ocm|历史 OCM 只读|
|not_screened、invalid_threshold|尚未成功筛查或阈值不在 0 至 1 之间|
|no_primary_jobs、unfinished_jobs|主任务为空或未全部成功|
|invalid_pair_or_window|缺少配对轨迹、同一对象或无法确认正时长交集|
|unknown_or_invalid_pc、pc_above_threshold|两侧任一历史 CDM 概率未知、非法或超过阈值，含已失效的预测|
|newer_trajectory|同对象和来源有更晚上传的 candidate 或 definitive，上传时刻相同按 seq 排序|
|catalog_conflict|对象或目录关联异常、时间无法解析或时间与序号同时冲突|

相较旧服务，新增时间交集和目录顺序检查。完整且无事件的有效批次可晋升。历史候选若存在缺失的时间或关联数据，会保留原状态。

### MCP 根数传播

`propagate_gp` 的 `elements` 接收下文 HTTPS 接口的 `gp` 或非空 `tle` 子对象。输入不包含文件路径、凭据或网址。propagate_gp 不连接数据库，调用者自行保留来源和获取时间。

```json
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"propagate_gp","arguments":{"elements":{"line1":"1 00005U 58002B   00179.78495062  .00000023  00000-0  28098-4 0  4753","line2":"2 00005  34.2682 348.7242 1859667 331.7664  19.3264 10.82419157413667"},"count":3,"step_ms":60000}}}
```

从原始历元或相对偏移 `offset_ms` 开始。也可改传绝对 UTC Unix 毫秒 `start_epoch_ms`。所有点应在原始历元 ±7 天之内。默认 1 点、间隔 60000 毫秒，最多 1024 点，步长范围 1 至 604800000 毫秒。任一点失败则整批报错。返回 `element_epoch`、`start_utc`、`end_utc` 保留小数秒，`states[].epoch_ms` 向下取整到毫秒。双目标使用相同的绝对 UTC 起点，选择默认 EME2000 后将 `states` 分别传给 closest 或 screen。禁止把 TEME 输出直接当作 EME2000 使用。

## 下载清单和刷新时间

```sh
spacesafety sources-download --list
spacesafety sources-download --list --only space-track-gp,spacebook-omm-json
spacesafety sources-download --status --db data/spacesafety.sqlite
spacesafety sources-download --status --only space-track-decay,discos-orbits
```

两种模式均不联网。--list 直接读编译进 Rust 的清单，不读配置或数据库。共 25 项，含历史路径、格式、认证要求、用途、旧刷新周期和估算 MB。清单中的 GP 路径用于历史 3LE 归档，当前直采使用 JSON。估算总量不代表本轮传输量。

--status 以只读事务查看指定账本，省略 --db 时沿用 data-schedule 的数据库配置。筛选项以逗号分隔，空项、重复、未知来源和 OCM 均拒绝。单项账本错误显示 invalid_ledger，保留其他结果并返回非零退出码。

- rows 中的 id 对应归档目录，sync_id 对应已有 Rust 同步入口。catalogue_minutes 是旧清单周期，interval_minutes 是生效周期。last_success_utc 与 next_allowed_utc 为 UTC 时间。旧 Spacebook OMM 的两个名称和当前公开同步来源共用刷新判断，最低间隔 240 分钟。旧 space-track 刷新记录也约束 GP。
- due 只描述到期情况。eligible 列出已到期、有直采入口、具备所需本地配置且当前预算未耗尽的候选项。它不验证远端授权，也不预留额度。实际同步前需再取得执行权，实际请求仍逐次扣减预算。Space-Track 配额沿用本机调度配置，--db 仅选择来源账本。
- sync_block 为 archive_only 代表该项只有历史入口。credentials_missing 和 budget_exhausted 分别表示缺少配置和配额耗尽。只读报告不输出凭据或上游错误原文。

### 四站编目覆盖与查缺

在项目根目录执行 `spacesafety catalogue-coverage`。本机只读事务扫描已有投影，按 NORAD 归并，不联网，不写回来源表。输出聚合计数，不返回目标编号或原始值。未配置真实数据的部署可先运行 `catalogue-fields` 核对表和原件。

- 每组的 membership_order 给出来源顺序。source_sets 和 accepted_sets 为 16 项的数组，下标为站点组合，各站权重依次是 1、2、4、8，即 Space-Track、Spacebook、DISCOS、KeepTrack。下标 11 代表 Space-Track、Spacebook、KeepTrack 三站同时出现且无 DISCOS。前者按出现的记录统计，后者剔除身份隔离的站。下标 0 也保留，两个数组的合计各为本组对象数。可靠关联的零编号行算入 KeepTrack。仅表示本地来源出现情况，不证明参数完整或身份已获外部确认。
- KeepTrack 的名称等于 UNKNOWN、UNKNOWN OBJECT 或 TBA - TO BE ASSIGNED 时仅保留为 placeholder 证据。
- `all.objects` 是四站来源表中有效整数编号的并集，取值为 1 至 999999999。Spacebook 状态经参考表关联，未关联行按表计入 `tables.*.unlinked_rows`。同站多表不重复计算对象。隔离的对象保留在分母中。
- `leo.objects` 采用 `SatcatEntry::leo_status` 的 included 判定。仅计入公开 SATCAT 中地心 ORB、无再入日期、近远地点高度有效且远地点低于 2,000 km 的目标。此口径不能证明目标仍在运行。`membership` 给出全部分类和缺失依据，`satcat_only` 单列公开表独有的目标。缺 SATCAT 时 `satcat_present=false`，LEO 数量不可用于判断实际规模。
- 每个分组的 `fields.<key>.available` 除以该组对象总数即覆盖率，空组无比例。字段仅限已有投影的语义键。`missing` 包含没有有效候选的全部对象。`differing` 按去除首尾空白后的文本比较，`cross_source_difference` 要求至少两站有可用值。时间、单位格式或分类体系可能导致差异。人工偏好不影响这些数量。
- `fields.<key>.sites` 只列出登记该语义键的站点。各站的 available、filled_by_others、missing_after_merge、unverified 互斥且合计为该组对象数。前者包含仅此站有值的 exclusive。仅当该站对应表有目标行、列存在、身份通过但无有效值时，才区分其他站能否补齐。无对应行、缺列或身份隔离均为不可验证。excluded 表示有候选被排除，可与其他计数重叠。
- 描述键 manufacturer、configuration、motor、purpose、bus、gcat_dest 的内容去掉两端空白后若仅为问号，保留原候选，排除理由为 placeholder。GCAT 的不确定性标记仍可为问号。
- `providers.<接收站>.enrichment` 只统计身份通过且存在的本站对象。objects 为这个分母，supplemented_objects 为从其他站取得至少一项补入或扩展的去重目标数。按默认自动选择汇总，不读取个人偏好，不计算独立公开参考。
- 每个接收站视图的 native 是有统一选值且保留本站合格候选的项数。单体视图的 filled 在此拆为 filled（本站有对应行列但无有效值）和 unverified（本站登记过此键，快照缺对应行或列）。extended 指本站未登记的参数。missing 指统一无选值。五项合计等于 objects 乘投影语义键数。unverified 只统计实际获得的补入，口径小于或等于原 field_counts.unverified。
- `enrichment.by_provider.<提供站>` 按实际提供值的站点分组。objects 在这一对站点之间去重。filled、unverified、extended 各自列出键和次数。没有贡献的组合省略。示例路径 `leo.providers.space-track.enrichment.by_provider.spacebook.extended`。同一目标可得到多站补充，不能直接相加提供方的目标数。
- `providers` 中 objects、absent、quarantined 按目标计数，field_counts 按该站的目标与字段组合计数。不可将这些数量相加当作卫星数。unprojected 列出无直接表列的来源路径，其中 shared_projections 按 feed 和 path 给出共用列的对应关系。两种格式不重复计数。空表和缺表不能证明上游无记录。

### 解释候选差异

Rust `catalogue::fusion::Object::difference(key)` 返回可选的 `Difference`。CLI 和 MCP 的 `fields.<key>.difference` 对应下表，`needs_review` 表示有待复核的差异。原有 differs 与 differing_fields 始终按去除首尾空白后的文本比较。review_fields 统计其中需要核对的字段数，不代表测量错误数。没有可用候选、只有一条可用候选或原文一致时 difference 为空，不能据此推断来源齐全。

| 代码 | 解释 |
|---|---|
| same_day | 发射或再入的公历日期相同。只识别 ISO 日期、UTC Z 时间和 Spacebook 参考表的月／日／年午夜格式。未证明时刻相同 |
| same_number | 已标明同一单位的数值在十进制下完全相等，允许科学计数法，不作近似或单位换算 |
| check_dimensions | 两条合格记录的长度和直径交叉相等，需要核对尺寸轴，不得自动交换或拼成一个几何模型 |
| check_codes | 国家、发射场、类型等编码待核，不自动把历史国家或不同体系的代码合并 |
| unknown_epoch | 轨道参数数值不同，缺乏共同历元依据。采集时间不能替代轨道历元 |
| unparsed | 日期或数值格式不能按上述规则解析 |
| different_value | 其余值不一致，保留全部证据 |

仅前两类不计入待核差异。授权网页先列待核字段。全量与 LEO 的 difference_counts 分别按目标和字段组合计数，含同站多表差异。review_objects 和 dimension_check_objects 按目标去重。paired_dimension_objects 统计其中统一选值落在同一条来源记录上的对象。覆盖统计使用默认选择，不应用单个工作区的人工偏好。

当恰有两条合格记录同时提供长度和直径，且同名值不同、交叉值精确相等时，保留 check_dimensions。只提供直径的额外记录不会掩盖该提示。默认采用原长度优先级对应的整对值，不改写轴名。仅一项有生效的人工选择且该来源提供完整合格尺寸时，另一项跟随同一记录。两项人工偏好或仅有单轴的人工来源保留原选择。人工指定项仍标注 manual。交叉尺寸下自动选取同一记录时使用 reason 为 paired_dimensions。单字段请求先完成配对再过滤。各站 native 仍保留本站值。此规则不证明哪种轴向正确，禁止由此推导几何模型或碰撞半径。

### KeepTrack 身份关联

从 v0.1.238 起，若一行没有可解析的 NORAD 或国际编号，同次事务会将其登记参数写入 keeptrack_pending。仅保存当前批次的列投影。通过 `catalogue-pending keeptrack` 取得来源键，按原样交给 `catalogue-source keeptrack` 或 MCP 的 catalogue_source。键由行序和内容计算，重复行也分别保留。键只定位该批次中的一行，不能用于跨批次追踪、传播或推断卫星身份。正式表和待核表一起替换，失败时保留旧批。

catalogue-fields 的 latest_input 中，KeepTrack 的 pending.expected 对应 input.tle_epoch.skipped_identity。pending.rows 与 pending.nonempty 单独统计，不加入 projected_rows 或覆盖率。pending.state 为 same_batch 表示行数、采集时间和待核键格式通过检查，未验证每个原始值。旧版没有这张表时为 not_recorded。行数或时间不符时状态为 stale。

- 导入使用 [Space-Track 的 Alpha-5](https://www.space-track.org/documentation) 固定宽度编号。旧表中无可用原始 TLE 的零编号仅在三张独立编目投影与 KeepTrack 的关联都唯一且一致时使用。详见 [关联规则](CATALOGUE-FINAL.md#keeptrack-无编号关联规则)。
- `catalogue-object`、MCP `catalogue_object` 和授权全字段页共享只读查询。identity_link 返回原始编号 0、国际编号和三个核验来源。原始编号的排除代码为 provisional_id。不得由此构造轨道。覆盖报告 tables.keeptrack_object 下的 linked_by_cospar 和 linked_leo 分别表示全量和在轨 LEO 的关联数，unlinked_rows 只计剩余未关联行。quarantine_reasons 按站汇总已编号来源的隔离原因。
- 独立 Rust 调用方需先核对完整快照中每张表的唯一性，再把 CelesTrak 对照传入 `fusion::fuse_confirmed` 的 ConfirmedIdentity。函数核对输入的 Space-Track、Spacebook 和 KeepTrack 行，拒绝冲突或不完整的国际编号。普通 `fusion::fuse` 和仅有调用方输入的 `fuse_catalogue` 继续拒绝不匹配编号。

### 四站按对象查询

客户端证书认证通过后，在浏览页选择“四站联合编目”，或打开 `/browse?evidence=1&q=81008`。纯数字精确匹配 NORAD，其他文本按已编号来源记录的名称、别名、载荷名或国际编号做字面子串匹配（ASCII 忽略大小写）。空查询列出全部有效编号，每页 20 项，`page` 从 1 开始。原始值命中只说明有候选，展示值以联合选值为准，隔离记录不能作为身份依据。匿名预览不开放此入口。

在已配置客户端认证的 Rust HTTPS 服务上，从 `/catalogue/25544` 打开“全部字段与来源”，或直接访问 `/catalogue/25544?evidence=1`。展开单项可查看各来源的原值、字段路径、表列、时间与排除代码。分母为全部已投影语义键的数量，包含没有任何候选或候选全部被排除的键。各站卡片按本站已有、其他站补缺和其他站新增字段分组。展开非空分组后，选择字段可定位到该站视图使用的候选。本站有值时可能与统一选值不同。各站共享同一组字段，数量不可跨站相加。缺记录与身份隔离分别提示，仍无可用值的字段在卡片下方单独列出。差异按可用原文比较。沿用下述 CLI 的选择逻辑，常用对照页的公共源显示偏好不会改变四站选择。匿名预览不提供四站明细。单页按编号读取，不触发同步。

单星编目按 `enrichment.audit.<接收站>` 核对。仅 present 有审计结果。confirmed 与 unverified 都按字段映射到提供站，两者互斥且并集为该站 filled。前者要求快照中有匹配记录及实际列，表示没有可采用的本站值，不证明提供方原始数据库为空。缺列、缺对应行或只提交手工数据时归入后者。missing 列出本站登记且全局无选值的键，包含轨道整组选择导致的暂缓项。它和整站缺失、extended 分开处理。通过 filled 下标查看 fields 的证据、原因与时间。

在仓库根目录运行 `spacesafety catalogue-object 25544`。输入为 1 至 999999999 的十进制 NORAD 编号。只读访问现有基础库和可选宽表，不联网，不添加数据库文件。未知对象返回错误。此接口用于本地编目分析，不能直接发布含授权来源的结果。

Rust 调用方可直接使用 `spacesafety::catalogue::fusion::{Record, fuse, Object}`。每条 Record 代表一行已登记的来源表，values 按 CATALOGUE_FIELDS 语义键填入源文本或无损数字字符串。保留同表重号记录。sb_status 必须与 sb_reference 一起提供，其他表必须含同一 norad_id。fuse 的第三个参数按语义键指定优先表。Object::value 读取选中值，Resolution.selected 是 records 中的下标。

|CLI 返回字段|含义|
|---|---|
|tables|每张表是否存在、是否匹配、缺少哪些登记列。单表同一编号超过 64 行时拒绝返回截断结果|
|fields|仅含有候选的语义键。value 为文本或 null，单位见 unit。selected_index 从零起，指向本字段 evidence 数组|
|evidence|候选的原表值、来源、路径、列、时间和排除原因。record_index 用于关联同一条记录的多个字段。observed_at 为入库表记录的更新时间或采集时间，可能缺失|
|reason|manual 人工选择、single 仅一个可用候选、priority 按优先顺序、excluded 无可用候选|
|differs|可用候选的去空白文本不同。格式、精度和时间表达也可能不同，不能据此直接判定哪个来源错误|
|quarantine|同站同表重号、国际编号冲突、Spacebook 组内 ID 不一致。受影响站点保留证据，不参加选值|
|unused_preferences|宽表 wide_override 中已失效或语义不对应的选择。仅此表明确记录的偏好会被读取。不会从旧宽表的默认值推断人工意图|

默认优先 Space-Track、Spacebook、DISCOS、KeepTrack。直径优先 KeepTrack，形状优先 DISCOS，国际编号先核对 Space-Track 与 DISCOS。同站优先编目 CSV 和状态表，其次为明细及其物理和发射记录，再取传播用精简编目与旧表。身份冲突时，若缺少唯一可信的 Space-Track 国际编号，停止自动选择。已有人工选择不能绕过隔离和占位排除。Spacebook 估计质量与平均硬体半径同时为 5 时不选取该物理行的测量。KeepTrack 碎片占位值按兼容规则排除。有效零倾角和否定布尔值保留。

GCAT 归属和轨道类型使用 gcat_owner、gcat_orbit_type，KeepTrack 归属为 keeptrack_owner。发射质量、干质量、估计质量和总质量分别保留。预测再入时间不覆盖已确认再入时间。字段优先级仅供展示，未作新鲜度裁决。不得拼合不同历元轨道或直接用于碰撞计算。

### Spacebook 编目离线回放

在项目根目录指定已有基础库。先执行 `spacesafety catalogue-spacebook --check` 核对关联、时序和目标列，再显式执行 `spacesafety catalogue-spacebook --apply`。最后运行 `spacesafety catalogue-fields` 核对基础表字段。三条命令均不请求上游。--check 使用只读连接和临时表，不执行写入触发器。--apply 会在一个事务内替换下表五张来源表，保留旧 satcat、sb_catalogue 和其他站点的数据。

|最新归档|来源表|关联方式|
|---|---|---|
|spacebook-satcat-csv|sb_reference|norad_id 主键和唯一 comspoc_id。保留来源日期、轨道参数原文及单位定义|
|spacebook-satcat-supplemental|sb_status|spacebook_id 对应 comspoc_id，保留状态、协方差和参考星历时间范围。布尔值使用 0、1 或 NULL|
|spacebook-satcat-details|sb_details、object_physics、object_launch_info|norad_id 对应编目，同时检查来源 ID 和双方均有值的国际编号。明细表保留 GCAT 标识、总质量、各项质量及尺寸标记等|

每条编目必须有唯一的同 ID 状态，详情可为编目子集。状态采集时间不早于编目时，允许多出尚无参考编号的状态行。pending_status 为这类待核行数。它们只按 Spacebook ID 读取，不进入 NORAD 和 LEO 统计。缺文件、重复主键、详情缺号、关联冲突、早于现有表的快照或单表缩减超过 10% 时拒绝替换。每张表 updated_at 保存对应原件的采集时间。编目 CSV 和补充 JSON 各限 128 MiB，详情 JSON 限 512 MiB。详情 CSV 供宽表和独立核验使用。单独执行 sources-load --only spacebook-satcat-details 只刷新三张详情表。需要一致的五表快照时使用完整回放。

### 直接同步的输入字段统计

`spacesafety catalogue-fields` 的 latest_input 按 space-track-satcat、discos-objects、keeptrack-catalogue 分开报告。仅直接同步成功后才写入 catalogue_input_audit，每站只保留最近一份聚合记录，与来源表同事务。失败、跳过、预览均不替换记录。Spacebook 的 JSON 和 CSV 使用 catalogue-verify 按原件核对。

|state|含义|
|---|---|
|not_recorded|没有本功能写入的成功记录，旧库不会自动推造统计|
|same_batch|当前投影行数、各行写入时间与记录一致，未发现统计截断|
|partial|上述批次条件满足，但缺少旧检查点的早期输入或未知字段超限|
|stale|当前表缺失、行数或写入时间不符，不能将旧输入与当前投影直接对照|
|invalid|统计记录不可解析、超限或与登记结构不符|

same_batch 不证明来源最新或值逐项相同。更新后仍需查看调度状态。projected_rows 记录当次写入行数。仅在批次条件满足时，projected_nonempty 按统一字段名给出当前表的非空数，含待关联或未采用值。input.rows 为已统计输入行数，KeepTrack 包括去重前和无身份行。input.known 按来源路径列出 seen、nonempty、parsed_empty 和 skipped_identity。数字 0 和 false 算非空。parsed_empty 表示原有输入在转换后为空，包括无效测量、占位和文字 null。计数差不直接等于缺失目标数。

Space-Track 检查 SATCAT 顶层键，DISCOS 检查 id 和 attributes 直接子键，KeepTrack 检查批量对象顶层键。未登记键以 feed 下的 unknown_sha256 表示，对完整路径取 UTF-8 SHA-256，DISCOS 带 attributes. 前缀。仅保留前 128 个不同摘要，超出部分计入 overflow_occurrences。未保存未知键名或值，不展开子结构，也不能从这些计数恢复来源参数。需取得实际响应确认语义和单位后再登记。DISCOS 部分进度只存检查点，全部分页成功后再发布。

### KeepTrack 批量字段检查

`spacesafety sync-keeptrack --dry-run --input sample.json` 离线读取批量对象数组。预览及批量同步成功且取得快照时返回 catalogue.field_audit。单目标查询、跳过和失败不提供这份统计。

- known 按登记的顶层输入键计数。seen 为含此键的行数，nonempty 排除 null、空白字符串和空容器。数字零与 false 计入非空。非空且无法识别对象计入 skipped_identity，有身份但解析后该字段无值计入 parsed_empty。后者包括格式不合法、无有效 URL 或被物理量正值规则排除的值。
- tle1 用于两个标识和历元，原始行只计一次。tle2 单列 orbital_tle2。未知顶层键按原名 UTF-8 的 SHA-256 十六进制摘要统计 seen 和 nonempty，最多保留先出现的 128 个摘要，其余出现次数记入 overflow_occurrences。这些计数不检查嵌套结构或部分解析损失。
- `catalogue.field_audit.tle_epoch` 按输入行统计 valid、missing_pair、unassigned、identity_conflict、invalid_format、invalid_date、invalid_orbit 和 skipped_identity。没有发生的原因不列出。有效行在主表保存 UTC 文本 tle_epoch，单对象响应为 tleEpoch 和 tleEpochStatus。列值来自第一行的历元，需第二行共同验证。缺行、身份不符、日期或轨道解析失败时不写历元。缺少有效编号的历史行不能由关联编号推导历元。
- Rust 的 `spacesafety_gp::checked_tle_epoch(norad, first, second)` 返回 UTC DateTime 或 TleEpochError。核对两行格式和校验和、编号、年积日及 SGP4 初始化。小数日最后一位为 864 微秒，按整数换算。只有历元不能传播轨道。不得用 fetched_at、其他站点或历史快照时间填充。
- 重复按有效 NORAD 或无编号时的国际编号判断。只有解析后的完整 JSON 记录摘要相同才折叠，未映射参数的变化也算冲突。摘要仅用于临时比对。冲突返回 duplicate_identity_conflict，拒绝更新，保留上次成功快照。默认批量同步不保存 TLE 原文。
- 重复行与无身份行参与输入统计。去重后投影覆盖率仍读 catalogue.coverage。报告不保存输入原文，不能用于重建或补证历史快照。

### 同一记录的编目轨道摘要

`fusion::ORBIT_SUMMARY_FIELDS` 列出 period_min、inclination_deg、apogee_km 和 perigee_km。这四项均为编目描述。完整仅表示四项均有选值，不证明历元、精度、当前在轨状态或传播适用性。

- 统一选值优先来自有效项最多的单行。数量相同时沿用 Space-Track、Spacebook 的优先顺序。周期必须为正，倾角含 0 和 180 度，高度必须为有限数。远地点低于近地点时两项均保留为排除证据，标记 inverted_heights。
- 有效人工选择指向一行时优先该行。有效偏好分属多行时整组不选，保留未生效偏好。所选行缺少的值不从其他行拼入。GCAT 历史字段独立。采集时间不能充当轨道历元。
- 本地 catalogue-object、catalogue_object 和认证证据接口可返回独立的 public_orbit_reference。仅当四项均无候选且无身份隔离时，按 NORAD 和完整国际编号在 Space-Track、Spacebook 与 CelesTrak 三表双向唯一核对。取 ct_satcat 的地球在轨记录，要求高度有序且在 [0,2000) km 内，倾角 0 至 180 度，周期采用保守的 80 至 130 分钟展示范围。仅接受空字符串、NEA、NCE、NIE 状态码。缺少可用参考或未请求相关字段时省略此对象。
- public_orbit_reference.fields 按请求仅保留 period_min、inclination_deg、apogee_km、perigee_km 中对应的数值。provider 为 celestrak，table 为 ct_satcat，data_status 为原状态，usage 固定为 catalogue_only。无可传播历元保证。不进入顶层 fields、enrichment、覆盖数或传播输入。纯输入 fuse_catalogue 不读取外部目录。
- 自动选值的 reason 为 orbit_record。别行有可用候选但本组未采用的字段为 orbit_withheld。此时 value、selected_index 均为空，保留 evidence 并计入 enrichment.missing。站点视图只解释单个字段来源，不作为联合轨道摘要。按需查询在整组选择后裁剪。
- catalogue-coverage 的 all 和 leo 各自提供 orbit_summary。complete、partial、none、mixed 分别统计四项同记录、一至三项同记录、无选值和跨行混合的对象。mixed 应为零。字段 available 统计统一有选值的目标，withheld 是 missing 中仍有其他可用候选的子集，各站 available 仍统计本站可用候选。

### 四站编目证据 HTTPS 查询

`GET /api/v1/catalogue/{norad_id}/evidence` 是 SpaceSafety 的只读扩展。使用与运营方工作区相同的双向 TLS、证书登记、吊销和限流。例子使用本机 Rust HTTPS 服务，调用端需配置自己的证书。

```http
GET /api/v1/catalogue/25544/evidence?fields=name,length_m,mass_kg HTTP/1.1
Host: localhost:3443
```

- NORAD 编号为 1 至 999999999 的十进制数字。省略查询参数时，成功响应直接对应同一快照下 `catalogue-object` 的 result。仅有公共 SATCAT、GP 或旧宽表记录时返回 404。原 `GET /api/v1/catalogue/{norad_id}` 保留原有来源对照契约。
- 仅接受一个 fields 参数，使用逗号分隔已投影的语义键，区分大小写。不接受空键、重复键、未知键和其他参数。按完整对象核对身份、占位、人工偏好和差异后再投影。fields 下保留所请求键的完整候选，缺项仍见 enrichment.missing。已排除候选仍可能保留在 fields，选值为空。
- selected_fields、selected_providers、differing_fields、review_fields、unused_preferences 及各站补全引用仅针对所请求字段。quarantine、identity_link 和 tables 是对象级证据，按原样保留。字段选择可减少传输量，不能作为字段级权限控制。授权仅适用于有权查阅各站证据的客户端。
- 状态码包括 400 参数错误、401 缺认证、403 拒绝访问、404 无对象、422 响应超过 384 KiB、429 限流、503 指定宽表不可用。响应禁止缓存。不会请求外站、写库或处理轨迹。未认证预览不提供此接口。

### 按来源查看补全结果

对 `fusion::fuse` 或 `fusion::fuse_confirmed` 的返回值调用 `Object::enrichment()`。Enrichment 按四站返回 ProviderView。ViewField 借用原对象的文本，提供 provider 和 candidate，后者是该语义键 Resolution.candidates 中的下标。Rust 示例见 [catalogue.rs](../examples/catalogue.rs)。

CLI `catalogue-object`、MCP `catalogue_object` 与 `fuse_catalogue` 返回 enrichment.providers。每站状态 present、absent、quarantined 分别表示有记录、无记录、身份隔离。仅 present 有补全视图。三个映射都以语义键为键，以该字段 evidence 的零基下标为值。下标 0 有效，不能用真假判断。

- native 保留本站有效候选。多表按本站优先级选择，统一选值也在本站时直接采用该选值。全库人工选择另一站时，本站已有值仍保留。
- filled 由全库选值补入本站登记范围内无可用候选的键。原因可能是没有对应子表、列或记录、值为空、候选被排除。不能仅凭此项判断上游漏报。
- extended 由全库补入本站未登记的键。保留原语义及其真实来源，包括其他站的专用字段。禁止改写成本站实测。
- enrichment.missing 为所有站都没有有效选值的已投影键，按对象共享。present 的三类合计等于 selected_fields。缺站或隔离站的三类始终为空。

例如读取 enrichment.providers.keeptrack.filled.name 得到 i 时，从 fields.name.evidence[i] 取来源和值，单位及差异见 fields.name。复核证据需结合 tables 和 identity_link。视图只能作描述性查询，禁止拼接不同历元的轨道。

### 编目原件核验

在项目根目录执行 `spacesafety catalogue-verify`。命令使用现有基础库的只读事务与 data/archive 中最新的同名编目原件。既不访问网络也不操作轨迹。按来源 ID 或 NORAD 查原表，不使用合并后的回退值。每个来源最多 100 万个不同键，CSV 与 JSON 文件分别限 128 MiB 和 512 MiB。采集时刻优先按归档日期和文件名取得，无法解析命名时按现有导入规则使用文件时间。

- states 汇总各输入状态。matched 表示所检查的原件与已登记投影相符。review 表示需复核，missing_archive 表示缺原件，not_archived 表示不留原件，verification_failed 表示读取、解析或核验失败。单个输入失败仍报告其他输入。退出成功只表示生成了报告。
- feeds 逐项提供 rows、invalid_keys、duplicate_keys、unknown_paths 和 missing_paths。明细 CSV 通过同一语义键对照 Spacebook 明细 JSON 所用三张表。重复原件键仅比较首次出现者，并标记复核。缺少整张表或定位列时标记 missing_table_or_key。
- tables 逐表列出匹配键、原件独有行、表中未匹配行、重号和缺列。仅比较能关联的行。没有物理或发射子对象时，允许相应子表无对应行。每项字段统计 exact、numeric、boolean、empty 及 only_archive、only_table、different、unsupported。different_cells 为后四类之和。字符串忽略首尾空白，数值按实际 SQLite 存储类型转换，浮点按有限 f64 比较，不保证原始数值文本完全一致。
- 结合 `catalogue-fields` 查看未登记路径与表列。原件与当前表可能来自不同刷新批次，差异需核对采集时间。不得把缺档、空表或两端均为空解释为源站数据完整。

### 四站字段清点

从仓库根目录执行 `spacesafety catalogue-fields`，或直接在纯 Rust 项目引用 `spacesafety::catalogue::{CatalogueField, CATALOGUE_FIELDS}`。每条定义给出 feed、原始字段路径 path、语义键 key 和对应的本地表列 projection。provider() 合并同一站点的不同接口。unit() 仅标注明确的物理单位。KeepTrack 的 norad_id 和 cospar_id 均由 tle1 提取。legacy 表示历史列名。相同语义键仅表示待对照的候选字段，仍需检查编号、时间和质量。

命令只读现有基础库与 data/archive 各编目入口最新文件。按行扫描，输出 result 下的统计，不输出行值、不触发请求或建库。文件以日期目录和文件名排序。单份 JSON 上限 512 MiB，单条 JSON 上限 1 MiB，CSV 文件上限 128 MiB。每份文件最多 1,024 个字段。重复 CSV 表头、损坏文件或空记录集会使审计失败。

|结果|解读|
|---|---|
|archives|observed 已读原件，missing 未找到原件，not_archived 不留原件，local_only 仅历史表。unmapped 列出清单外路径。数组整体计作一个字段|
|tables|按表列计数。empty 表示表存在但没有记录。unmapped 列出未登记的业务列|
|fields|按语义键列举各站定义。archive_nonempty 和 local_nonempty 分开计非空行，零和 false 有效。null 表示没有对应证据，不能替换成零|
|archive_gaps|同一提供方原件中有非空值的键，在受检基础表中缺少映射列记为 no_column，有列但均无值记为 empty_column。某站无原件时两项均为空，必须结合 archives 解读|

字段清点不检查同一对象的内容是否匹配，也不统计宽表中的派生值。多个文件可能包含同一颗卫星，禁止把各文件行数直接相加。未映射字段需要补充定义并核实语义后才能参与合并。

### 轻量联合编目调度

在项目根目录运行。写入时必须显式配置已有数据库，优先使用 SPACE_SAFETY_BASE_DB，其次 SPACE_SAFETY_DATA_DIR，最后 SPACE_SAFETY_DB。

```sh
spacesafety data-schedule --catalogue --status
spacesafety data-schedule --catalogue --once --dry-run
spacesafety data-schedule --catalogue --once
spacesafety data-schedule --catalogue --loop
```

前两条只读。credential_status 只表示配置情况，认证结果以实际同步为准。process 优先于当前目录 .env.local 中的首个同名项 file。missing、empty_file、empty_process 表示缺失或空白，empty_process_shadows_file 表示空环境变量遮蔽了文件中已填的值。temporary 仅在当前进程生效。

Windows 上，data-schedule --catalogue 与 sync-space-track 均可附加 --windows-vault。后者只读 Space-Track 凭据，不弹窗、不保存。使用 --status 检查来源，用 --only gp 刷新到期轨道根数。读取目标固定在 SpaceSafety/catalogue/ 下，Space-Track 的账号和口令成对保存在同一条通用凭据的内容中。来源标记 windows_vault。进程或文件提供任一非空账号项时不读取该组保存值，缺项可临时补齐。仅当一整组来自本次输入，且 --once 或 --loop 同时指定 --windows-vault 和 --prompt 时，在请求前按站保存为 Local。只读模式不保存。库读取或写入失败时停止，不改用明文文件。启动时读取一次，轮换后需重启。

--dry-run、--once 和 --loop 可附加 --prompt。本机终端隐藏输入，仅补齐缺项，空行跳过。用户名缺失时必须同时输入配套口令。循环使用启动时的文件配置，修改配置后需重启，库路径变化仍会中止。--status 和无人值守任务不使用 --prompt。演练退出后不会带入下一次运行。

单轮和循环均遵守既有冷却、禁用、租约和提供方配额，不支持 --force。sources 显示 Space-Track SATCAT、Spacebook 精简 SATCAT、DISCOS Objects、KeepTrack 编目和用于 LEO 分类的 CelesTrak SATCAT，只写直接投影。archives 只选择 Spacebook 编目 CSV、补充状态、明细 JSON 与核验 CSV，单路下载，沿用这些来源的归档保留设置。不调度 GP、轨迹、OCM、事件或环境数据。

book 只执行 Spacebook 五表联合发布，成功后清除该待办。其他站点的归档摘要和已有待办留给完整调度。明细更新需要的宽表、分类、主库重建也留待完整调度。运行轻量模式无需这些库。失败时查看 failed 和 book.pending。单轮失败返回非零。缺凭据以 sync_block 显示，其他可用源继续。partial 为真表示有阻碍或分页未完成，即使退出码为零也不能认定四站均已同步。

DISCOS 每轮最多推进一页。page_pending 为真时循环等待 5 秒后重新检查调度限制，否则等待 SPACE_SAFETY_SCHEDULE_INTERVAL_MINUTES（1 至 1440 分钟，默认 10）。每轮单独获取和释放归档锁，重新读取配置。数据库路径发生变化会停止。--loop 只在当前进程运行，不安装系统任务。

### 归档刷新与恢复

从项目根目录运行，先核对已有数据库路径和只读计划。SPACE_SAFETY_BASE_DB、SPACE_SAFETY_DATA_DIR、SPACE_SAFETY_DB 按顺序选择基础库。若均未指定，优先使用 data/spacesafety.sqlite。宽表默认位于 data/catalogue-wide.sqlite，可用进程环境变量 SPACE_SAFETY_WIDE_DB 指定。

```sh
spacesafety data-schedule --archive --status
spacesafety data-schedule --archive --once --dry-run
spacesafety daily-refresh --force --dry-run
spacesafety data-schedule --archive --once
spacesafety daily-refresh
spacesafety catalogue-classify --wide
```

- --status 和 --dry-run 仅读取本地计划。其余刷新调用会写库、归档和执行保留策略。25 个归档入口与 KeepTrack 六项、SOCRATES 各自使用台账。缺少凭据时跳过相应服务。daily-refresh --force 请求刷新归档并重跑五个基础步骤，仍遵守禁用、冷却和配额，附加来源保留独立节奏。禁止保存 OCM。
- 首轮核对已有归档摘要。refresh_seen 和 refresh_pending 在同一事务内记录最新成功摘要和待办步骤。按依赖执行其他站装载（load）、Spacebook 编目（book）、宽表、分类、事件。定时模式另处理轨迹和主库，每日模式留待下次定时运行。失败步骤保留，独立事件仍可继续。可修复输入后重跑。相同摘要不新增任务。
- book 使用独立的 refresh_seen 键（book 加冒号和来源 ID），升级时补处理旧台账。spacebook-satcat-csv 或 spacebook-satcat-supplemental 变化只安排 book。spacebook-satcat-details 变化还会安排宽表、分类、主库。明细 CSV 继续供宽表读取。使用 `spacesafety data-schedule --archive --status` 查看 pending、order 和 counts，预览不下载、不写入。
- book 从归档目录读取最新文件，有调度摘要时核对内容。已有 sb_reference、sb_status 或任一配套输入时，三份原件须齐备。使用 catalogue-spacebook 的校验，在同一事务发布 sb_reference、sb_status、sb_details、object_physics 和 object_launch_info。失败时保留待办及原表，可在修复输入后重试。成功结果 mode 为 joint。只有明细的旧环境为 details_only，未配置输入时为 no_inputs。此规则用于归档调度，手动 sources-load 仍可单独选择来源。
- catalogue-classify --wide 默认预览，追加 --apply 才写入。按宽表 NORAD 集合分类，保留原九源证据。原分类中若有宽表缺失的编号，写入将回滚，需先核对覆盖范围。刷新输出 shrank，宽表存在时即使没有重建也会逐项检查分类编号。aligned 为 null 表示尚无宽表，false 表示校验失败。修复源数据后可用 daily-refresh --force 重建。
- data-schedule --archive --loop 默认每 10 分钟轮询，可用 SPACE_SAFETY_SCHEDULE_INTERVAL_MINUTES 调整。独占库和归档锁。二进制替换后在下一轮开始前退出。schedule-keepalive --status 仅读取循环锁，未运行时返回非零。Linux 下 schedule-keepalive 按需启动，日志在 data/logs/data-schedule.log，--install 显式写入当前用户 cron。与 systemd timer 二选一。开发环境不启用。

### 统一归档调度

```sh
spacesafety sources-download --sweep --db data/spacesafety.sqlite
spacesafety sources-download --sweep --only space-track-gp,spacebook-eop,discos-objects --concurrency 2 --max-pages 4
spacesafety sources-download --sweep --only spacebook-omm-json --force
spacesafety sources-download --loop --concurrency 1 --prune
```

- --sweep 执行一轮，默认检查清单全部 25 项。--only 可跨提供方选择，不接受未知、重复或 OCM 来源。--loop 每轮完成后等五分钟再检查，按行输出 JSON，失败后继续。开发环境未启用常驻下载。普通 data-schedule 不开启归档。
- --concurrency 须为正整数，默认 3。Spacebook、Space-Track 和 DISCOS 最多三路并行，各自顺序执行。--max-pages 只分配给本轮 DISCOS 任务。--force 对已到期来源禁用条件请求，不能跳过执行权、禁用、限频、预算或退避。Space-Track 和 DISCOS 已使用无条件请求。
- 沿用已有数据库和归档目录。--once、--sweep 及 --loop 为账本旁的 .sources-download.lock 后缀文件及归档目录内同名隐藏文件取得系统锁。锁随进程退出释放，文件可保留。循环在等待时也持锁。请勿删除正在使用的锁文件。旧部署切换时先停掉旧下载进程。
- skipped 标出未到期、禁用、已有任务、缺凭据或配额等原因。partial 表示有来源受阻或仍有分页待续。created 和 reused 区分新建与复用文件。单轮实际请求失败、账本损坏或清理失败返回非零，其他提供方仍可完成。仅因缺少凭据或未到期跳过时不报下载成功，调用方应同时检查 skipped、partial 及 rows。
- 默认不清理。显式 --prune 仅对本轮创建文件的来源和格式应用分层保留策略，清单位于归档目录同级的 archive-retention。需要先预览时请独立运行 archive-retention。兼容入口 npm run sources:download 沿用旧版自动保留策略，转调 sources-download --sweep --prune，可附加 --only、--loop、--force、--concurrency 或只读 --list、--status。上层 npm 任务仍有独立的重建判断。
- 归档调度不创建新数据库。--db 可指定已存在的文件，未指定时遵循 Settings 数据库选择顺序。不要与旧部署或其他调度同时写入同一实例。

### DISCOS 分页归档与核验

```sh
spacesafety sources-download --status --only discos-objects,discos-fragmentations
spacesafety sources-download --once --only discos-objects,discos-fragmentations --max-pages 4 --db data/spacesafety.sqlite
spacesafety sources-download --verify --only discos-objects --root data/archive
```

- 还支持 discos-launches、discos-launch-vehicles、discos-reference 和 discos-orbits。reference 顺序合并七类枚举，orbits 合并目的轨道和初始轨道。每次 --once 或 --verify 只选同一提供方。--once 需要现有数据库和 SPACE_SAFETY_DISCOS_TOKEN，使用 --db 或沿用已显式配置的数据库。禁止并行运行旧下载器。
- --max-pages 是 DISCOS --once 全部选中组共享的正整数页数预算。按清单顺序串行执行。省略时尝试完成所有到期组。pages_requested 为实际请求页数。预算用尽可能返回 partial 或 budget_reached，顶层 partial 为 true 时仍有未完成的工作。沿用同一个账本和归档目录再次执行即可续传。未到期时不会另补请求。
- 普通同步仅暂存投影。显式归档把校验后的记录按页压缩到同一 SQLite 事务，成功或重置后删除暂存行，数据库可复用空间。授权失败或限流保留断点并沿用全局暂停。断点从首次打开起有效 24 小时，过期后下一次获得执行权时重新开始。普通同步和显式归档不能接管对方的有效断点，变更归档目录也会返回 checkpoint_conflict。
- 完整组以 JSON 对象内的 data 数组发布，保留记录的属性、关联及其他字段，缺少 type 时补入资源名。分页元数据和 HTTP 头不进入归档。单页最多 100 条、解压后 4 MiB，单条序列化后最多 1 MiB。每组累计解压响应和最终归档分别限制 256 MiB。received 统计收到的记录，processed 统计写入业务表的记录，对象组同时返回 numbered（有号行）和 unlinked（待核行），两者之和等于 processed。数量按 DISCOS ID 计，不等于去重后的 NORAD 数。
- DISCOS 对象按来源 ID 存入 discos_objects。satno 缺失、null、空字符串或零时 norad_id 为 SQL NULL，不进入按 NORAD 的联合查询。非空编号只接受 1 至 999999999 的整数或十进制数字串，非法值中止发布。在线同步保留 xSectMin 的数值零，编目选择仍按测量有效性规则处理。
- sources-load 的 DISCOS 报告把待核行计入 imported 和 unlinked，skippedNoNorad 不再计这些行。原件核对使用 discos_id。catalogue-coverage 的 tables.discos_objects.unlinked_rows 可检查待核总数。补号随完整快照更新，同号多条来源记录继续隔离。总记录数或有编号记录数任一低于旧表的 90% 则拒绝发布。
- page_chain_sha256 对应依次处理的响应页摘要链，archive_sha256 和账本 sha256 对应最终文件。--verify 可搭配 --day YYYY-MM-DD，离线核对所选组的资源覆盖、重复编号、记录格式及文件名摘要前 12 位，输出完整摘要供独立比对。objects 可用 sources-load 读取，fragmentations 可用 ingest-events 读取。真实授权数据不随仓库发布。

### Space-Track 单次归档与核验

```sh
spacesafety sources-download --status --only space-track-gp,space-track-satcat
spacesafety sources-download --once --only space-track-gp,space-track-satcat --db data/spacesafety.sqlite
spacesafety sources-download --verify --only space-track-gp,space-track-satcat --root data/archive
```

- 另支持 space-track-cdm-public、space-track-tip、space-track-decay、space-track-boxscore 和 space-track-launch-site。--once 和 --verify 每次只选一个提供方的来源，不支持 --force。旧下载器不能同时运行。日常轮询仍只更新数据库。
- --once 使用已有数据库，显式指定 --db 或沿用已配置的数据库位置。多个来源顺序共用登录会话、本机预算和常规直采的租约。每项独立提交，失败或进入退避时停止后续下载。未到期的来源不会专门补请求。请保管好授权归档，不提交到版本库。
- 每项只消费一次有效响应。GP 沿用直采的最近 10 天历元和未再入筛选，使用 JSON 更新计算表，从中提取与轨道要素匹配的原始 TLE，按编号生成带名称的三行文件（.tle），至少 8,000 组。processed 为响应目标数，archive_rows 为可归档组数，archive_missing 为本次响应未能导出的目标数。tle_unavailable 统计合并后本机表的缺失量。禁止从缺少原始双行根数的目标推造数据。
- 其他六项保留经过校验的 JSON 原文。Decay 显式归档请求全量历史，普通轮询仍允许增量。所有归档请求只接受扁平 JSON 数组，每行对象上限 64 KiB，拒绝嵌套及 OCM 标记。解压上限分别为 GP 64 MiB、SATCAT 和 Decay 各 80 MiB、TIP 16 MiB、CDM 8 MiB、Boxscore 与 Launch Site 各 2 MiB。
- response_sha256 对应解压响应，archive_sha256 和带文件路径的账本 sha256 对应归档内容。GP 两者不同。归档默认位于 data/archive，同内容复用已核验副本。--verify 可选 --day YYYY-MM-DD，离线检查目录中所选日期的最新文件、格式、数量及文件名中的摘要前 12 位，输出完整 SHA-256 供独立账本核对。同步到业务库沿用 ingest-tle、sources-load 和 ingest-events。

### Spacebook 单次下载与离线回放

```sh
spacesafety sources-download --once --only spacebook-omm-json,spacebook-satcat --db data/spacesafety.sqlite
spacesafety sources-download --once --only spacebook-omm-kvn,spacebook-omm-xml --db data/spacesafety.sqlite
spacesafety sources-download --once --only spacebook-spaceweather,spacebook-eop --db data/spacesafety.sqlite
spacesafety sources-download --verify --only spacebook-entity-tle,spacebook-xp-tle
spacesafety sources-download --replay --only spacebook-omm-json --db data/replay-new.sqlite
spacesafety sources-download --replay --only spacebook-satcat --day 2026-12-22 --root data/archive --db data/catalogue-replay-new.sqlite
```

--once、--verify、--replay 都必须指定 --only。12 个 Spacebook 入口均可单次归档和离线核验。公开 SATCAT 和 OMM JSON 另支持回放至新库。不能搭配 --force。普通 sync-spacebook 和 data-schedule 不归档原文。npm 下载入口已转调 Rust 统一归档调度。

--once 使用已有库，依次检查是否到期。每个到期来源最多一次 GET，JSON 同一响应验证后写入精简表和原始 JSON 文件。各来源独立提交，失败时停止后续下载。使用默认根目录 data/archive 或显式 --root。用于精简表的 SATCAT 和 OMM JSON 仅接受扁平对象数组，每个对象最高 64 KiB。解压后 SATCAT 上限 32 MiB、至少 60,000 行，OMM 上限 48 MiB、至少 28,000 行。拒绝嵌套数据、OCM 标记和不完整输入。

OMM KVN 和 XML 可独立归档，用于核对三种编码的目标数，不更新 JSON 计算表。两者分别至少间隔 120 和 1,440 分钟，解压上限为 48 和 96 MiB，最多 64 KiB 每行或每个 XML 事件，至少 28,000 个不同 NORAD 编号。三种编码共存时需考虑额外磁盘空间。默认轮询不请求备用编码。

其他八项只归档，不更新轨道计算表。以下名称均带 spacebook- 前缀。

| 来源后缀 | 格式与最低记录数 | 解压上限 | 用途 |
| --- | --- | --- | --- |
| entity-tle、xp-tle | 双行根数各 20,000 组 | 各 12 MiB | 核对行号、编号、校验和及星历类型 0 或 4，XP 不进入普通 SGP4 |
| satcat-details | JSON，60,000 个 NORAD 编号 | 128 MiB | sources-load 读取物理参数与发射信息 |
| satcat-supplemental | JSON，20,000 个实体 ID | 32 MiB | 状态与协方差信息按 Spacebook 实体 ID 匹配 |
| satcat-csv、satcat-details-csv | CSV，各 60,000 个 NORAD 编号 | 32、64 MiB | 详情 CSV 供 wide-build 读取 |
| spaceweather、eop | 固定列，各 20,001 条观测 | 各 12 MiB | ingest-events 只使用观测段，原件包含预报 |

--verify 在内存数据库中复用格式检查，不联网，不创建回放库。默认使用每项最新归档，支持 --day 筛选 UTC 日期和 --root 指定根目录。缺少所选文件或检验失败时返回非零退出码。成功时返回各项计数、文件路径及完整 SHA-256，文件名只校验前 12 位，需要核对历史原件时请比对独立保存的账本摘要。

文件按来源、UTC 日期和 HHmmss-摘要前12位.扩展名 命名。账本记录完整 SHA-256 和路径。仅在已有副本通过校验且精简表行数匹配时发送条件请求。304 或内容相同的 200 复用副本。原文缺失时撤下条件头，已知摘要对应的表有缺行时重建。result.archive_created 报告文件是否新建，status 反映数据库快照变化。没有 result 表示本次未下载。默认不自动删除旧文件。

--replay 默认选各来源最新的规范文件，--day 只取指定 UTC 日期的最后一份。重算文件摘要并核对文件名的 12 位前缀，再复用解析器和发布校验。--db 必须指向未占用的新路径，所有所选文件均通过后才发布数据库。输出完整摘要供另行核对。回放不生成在线刷新记录。文件名前缀只能检测部分损坏，不能证明来源。

同一来源只允许一个写入器。文件发布和 SQLite 提交之间若发生断电，可能留下没有账本引用的完整归档。恢复时应核对摘要和账本，避免把文件存在视为在线更新成功。

## 归档分层保留

```sh
spacesafety archive-retention --root data/archive
spacesafety archive-retention --root data/archive --db data/spacesafety.sqlite --manifest-dir data/archive-retention --apply
```

默认仅预览。按来源和格式分组，以 UTC 日期中午计算年龄。最近 7 天全部保留，7 天以上至 90 天每天留首末两份，更早每月留首份。每组最新件始终保留。仅处理清单内的规范普通文件，跳过未知目录、链接和 OCM。实际清理会移除部分内容唯一的文件，请先评估回放需求。

应用前暂停归档写入与其他清理任务。--apply 要求现有来源账本。显式指定 --db 可避免使用其他实例的配置。若该源正在抓取、摘要冲突或文件变化，清理中止。先在归档外保存清单，再把过期文件暂移到根目录内的 .retention-批次号 目录，按清单从零编号。提交时清空对应账本路径并保留完整摘要，随后移除暂存文件。提交失败时尝试移回原路径。断电或文件系统出错后须结合清单、账本和文件摘要核实暂存内容。此命令没有自动运行计划。

## 本地归档去重

```sh
spacesafety archive-dedupe --root data/archive
spacesafety archive-dedupe --root data/archive --db data/spacesafety.sqlite --manifest-dir data/archive-dedupe --apply
```

默认只读预览，输出扫描文件数、字节数、重复项、可去重字节数和实际删除数。旧命令 archive:dedupe 转发至同一 Rust 入口。只扫描历史下载清单的 25 种来源目录，以及符合日期、时刻、12 位摘要和指定扩展名的普通文件。OCM 目录、链接及临时文件不参与。相同来源用完整 SHA-256 与大小分组，按归档路径保留时间最新的一份。字节数为文件逻辑大小。

执行清理前请暂停归档写入及保留策略任务。文件系统和 SQLite 无法跨介质原子提交。显式指定 --db 或使用 SPACE_SAFETY_DB 时，账本必须已存在。两者均未提供时沿用旧版 data/catalogue.sqlite，如果也不存在则仅处理文件。清单放在归档目录外，记录计划移除项、大小、完整摘要与保留路径。先保存清单并更新同源账本引用，再复核文件并逐项删除。若中断，清单仅表示计划，可重新预览核对。历史 GP 兼容 JSON 和 TLE，两种格式分开处理。既有缺失路径仅在本轮扫描中有同源同格式的完整摘要匹配时修复，短摘要只用于复核仍在场的待删除件。

## 本地事件归档与编目关联

```sh
spacesafety ingest-events --report
spacesafety ingest-events --audit
spacesafety ingest-events --only cdm --date 2025-01-01 --check
spacesafety ingest-events --db data/events.sqlite --archive-root data/archive
```

--report 仅读取已入库摘要。--check 在临时表解析文件，标明 incoming 或 stored，不修改业务库。--audit 检查所有已存事件和可用的固定列历史归档，输出 failed、skipped，存在失败时退出码非零。审计的样本分布检查沿用历史数据集预期，如零概率和零坐标需要复核。解析器原样保留合法的零值。没有任何事件表时审计失败。可选历史归档或宽表缺失时显示跳过，仍需单独验收覆盖范围。

不加上述选项时执行写入。默认读取 data/archive 下日期目录中最新的匹配文件，--date 仅选择指定 UTC 日期，--only 仅选择一项。JSON 支持数组与完整 data 文档。环境 KVN 只接受 BEGIN OBSERVED 与 END OBSERVED 之间的观测。

| 选项 | 归档目录 | 存储规则 |
| --- | --- | --- |
| cdm | space-track-cdm-public | 最近距离从米转为千米，缺失 Pc 保持为空 |
| tip | space-track-tip | 保留消息和预报历元，经度归一化 |
| decay | space-track-decay | 保留原始时间精度与已确认再入优先级 |
| frag | discos-fragmentations | 保留缺失位置、日期和可用成员数 |
| boxscore | space-track-boxscore | 按国家合并 |
| site | space-track-launch-site | 按发射场编码合并 |
| eop | spacebook-eop | 13 列，核对 MJD 与日期 |
| weather | spacebook-spaceweather | 33 列，保留八个 Kp 值 |

单文件上限 512 MiB，单条 JSON 1 MiB，单行 KVN 16 KiB。未找到的来源标为 missing。找到的来源任一失败即取消本轮写入。归档时钟单独记录，同键遇到较新归档或不早于本次捕获的在线成功记录时只补缺口。有在线环境快照时仅补缺日，不修改大气驱动输入、在线抓取账本或配额。无下载、无 OCM 持久化。

分别对 Space-Track、CelesTrak 和已有宽表报告匹配数，CDM 列出第一目标、第二目标与双方匹配数。可通过 SPACE_SAFETY_WIDE_DB 指定宽表路径。匹配数量按事件记录计算，不代表独立目标数量或碰撞风险。兼容命令 npm run ingest:events 与 npm run test:events 调用 Rust 实现。

## 五源对照宽表

```sh
spacesafety wide-build --check
spacesafety wide-build
spacesafety wide-build --local --check
spacesafety wide-build --projected --check
```

默认从 data/archive 下的 space-track-satcat、discos-objects 两份 JSON 和 spacebook-satcat-details-csv 明细读取最新归档。基础库有 keeptrack_object 或 satcat 时，补入 KeepTrack 和名称含 Analyst Sat 的分析目标。缺少必需归档、空输入或无效结构会停止。兼容命令 npm run wide:build。

--projected 要求基础库已有带正 NORAD 编号的 space_track_satcat，同时读取 Spacebook 详情 CSV。DISCOS 从已入库的 discos_objects 读取。KeepTrack 与 Analyst Sat 补充规则保持一致。适用于已同步结构化编目、未保留全部原始 JSON 的机器。该命令不联网，不把 CSV 自动装载到基础库。需要物理参数和发射信息时，先执行 spacesafety sources-load --only spacebook-satcat-details。使用独立的 SPACE_SAFETY_WIDE_DB 进行预演和构建，再执行 spacesafety catalogue-classify --wide --apply。若基础库已有分类，先核对覆盖范围。

daily-refresh 和 data-schedule --archive 也接受 --projected，仅在执行宽表步骤时使用。首次切换请显式执行宽表和分类重建，后续保持数据库路径和模式一致。三种模式均返回 sources 和 missing_sources，后者列出贡献有效编号数为零的来源。sbsup 仅代表 Analyst Sat 补充记录。字段覆盖见 coverage。来源有编号不保证物理字段齐全或最新。

--local 从当前基础库读取 space_track_satcat、discos_objects 和 Spacebook 的 sb_catalogue、object_physics、object_launch_info，再加同样两路补充数据。只使用已有表，精简编目无法补出 CSV 全部字段。按 NORAD 并集生成，一行包含编号和 26 组字段，每组五个来源值及一个 __chosen。保留旧展示规则，非正数在宽表中为空，过滤 Spacebook 成对的 5 kg 和 5 m 占位模型以及 KeepTrack 部分碎片整数占位值。筛查计算继续使用原始业务输入。

--check 只读预演，不生成结果文件。返回每源编号数、字段覆盖、重叠与差异计数及恢复偏好数。运行时使用 SQLite 临时空间。实际写入默认路径为 data/catalogue-wide.sqlite，可由进程环境变量 SPACE_SAFETY_WIDE_DB 指定。归档、纯本地和 --projected 三种模式应使用不同文件。拒绝覆盖其他模式、完全丢失旧来源或总行数减少超过 10% 的结果。已有表在一个事务内替换。统计摘要在提交后单独替换同目录下的同名 -stats.json 文件，摘要发布失败会明确报告已提交数据库。

旧表首次迁移只能识别与当时默认来源不同的偏好。此后通过 __chosen 更新的显式选择单独保存，包括显式选中默认来源。选择为空会清除偏好。来源缺值时重建使用可用默认值，保留偏好直到原值重新可用。新建宽表后需重启已缓存路径的服务。

## 离线归档导入

```sh
spacesafety sources-load --check
spacesafety sources-load --only space-track-satcat,discos-objects --check
spacesafety sources-load --only spacebook-satcat-details --path /path/to/details.json --check
```

去掉 --check 会替换现有库中选定来源的全部对应表。兼容入口 npm run sources:load 调用同一 Rust 命令。工作目录下 data/archive/<来源>/<日期>/ 中按日期目录和 JSON 文件名顺序取最新文件。未找到时报告 missing，保留该源原表。--path 要求通过 --only 指定单个来源。分库时使用基础库，无需打开轨迹库。

| 来源 | 输入 | 目标表 |
| --- | --- | --- |
| space-track-satcat | Space-Track 编目数组 | space_track_satcat |
| discos-objects | 含完整 data 数组的 JSON:API 文档 | discos_objects |
| spacebook-satcat-details | 含物理模型或发射信息的明细数组 | object_physics、object_launch_info |

这些文件不同于公开的 Spacebook 精简 SATCAT 和 OMM。命令只处理本地 JSON，不联网，不写入 OCM、原始响应或取数账本。无有效编号的行跳过并计数，缺失的物理量保留为空值。标准路径 YYYY-MM-DD/HHMMSS-摘要.json 使用文件名中的 UTC 捕获时间作为 updated_at，其他文件回退到文件修改时间。复制归档可能改变修改时间，恢复历史版本请使用隔离库。

单文件限 512 MiB，单条 JSON 限 1 MiB。逐行解析后写入 SQLite 临时表，临时空间随有效记录数增加。--check 以只读方式打开业务库，校验输入、表结构和替换条件，不执行实际写入触发器。空批次、重复主键、未来时间、带下一页的 DISCOS 文档、覆盖较新记录或任一目标表缩减超过 10% 时拒绝替换。所有已找到且选定的来源共同提交，任一失败均保留原表。需要重算分类时另行执行 catalogue-classify --apply。

## Rust 数据刷新链

```sh
spacesafety data-schedule --pipeline --status
spacesafety data-schedule --pipeline --once --dry-run
spacesafety data-schedule --pipeline --once
spacesafety data-schedule --pipeline --loop
```

前两条只读，后两条按各源的时间窗口、租约和配额执行，需要显式指定已有数据库。单库使用 SPACE_SAFETY_DB，分库使用 SPACE_SAFETY_DATA_DIR 或 SPACE_SAFETY_BASE_DB 与 SPACE_SAFETY_ORBIT_DB。避免与 data-schedule --archive、daily-refresh 或其他刷新进程同时运行。去掉 --pipeline 可恢复原调度范围和输出结构。

启用后增加公开 Spacebook SATCAT 和 OMM，最短刷新间隔分别为 24 小时和 4 小时。按本轮结果决定本地任务，每个任务最多一次。只有返回 ok 的来源触发，unchanged、未完成的 DISCOS 分页及失败的来源均不触发。循环模式的高频观测线程独立运行。

| 来源 | 本地任务 |
| --- | --- |
| Space-Track GP | 从本地 GP 快照导入 TLE，分类，可选主库 |
| Space-Track SATCAT、CelesTrak SATCAT 或 GP、DISCOS Objects | 分类，可选主库 |
| Starlink 清单、KeepTrack Catalogue | 分类 |
| Spacebook、环境、交会等其他源 | 仅按源更新 |

调度导入跳过归档，不再登录或下载，不从精简的 Spacebook 表重建原始 OMM。需已有业务对象和轨迹表。主库默认关闭，追加 --rebuild-master 会在有关源更新后执行 master-build --skip-orbits，会替换已有主库结果，先评估空间和轨道摘要需求。此开关须与 --pipeline 一同使用。

返回的 pipeline 字段中，if_updated 表示预览中有到期的输入源，opt_in_required 表示未开启主库，skipped 表示未触发。各阶段独立提交，ok 表示成功，failed 表示失败。导入或分类失败时待执行的主库标为 blocked。单轮失败退出码非零，循环继续报告。已提交的来源不会回滚。当前没有持久重试队列，修复后需等下一次相关源更新或单独补跑失败阶段。旧归档加载和宽表构建尚未切换。

## 本地主库合并

使用 `spacesafety master-build --report` 读取已发布结果，`spacesafety master-build --check` 从当前来源只读预演。执行 `spacesafety master-build` 会在一个事务中重建字段声明、身份、星历选择、冲突和派生量五张表。加 `--skip-orbits` 跳过轨道摘要。大库请先检查预计行数并预留磁盘空间。详见[主数据库](MASTER-DB.md)。

纯 Rust 核心库提供 `spacesafety::catalogue::MasterClass::parse` 和 `spacesafety::catalogue::OrbitSummary::from_rev_per_day`。前者保留 11 类编目标记，后者返回周期（分钟）、半长轴及相对赤道半径的高度估计（千米）。输入无效返回 None。轨道摘要不能替代 SGP4 传播。

## 筛查参考轨迹重建

`spacesafety catalog-rebuild --dry-run` 只读预览，`spacesafety catalog-rebuild` 执行写入。兼容原 catalog:rebuild 命令。使用基础数据库，无需打开独立轨迹正文库。以排序查询逐对象选取一条参考，SQLite 临时表保留获选 ID。写入使用即时事务，仅删除过期引用并插入变动的引用，保留未变化记录的 updated_at。无合格输入却已有记录时，预览标记 would_empty，写入拒绝清空。

纯 Rust 库入口为 `spacesafety::catalogue::{ReferenceCandidate, select_reference, source_rank}`。调用方提供同一对象的一组候选。span_ms 为覆盖毫秒数，end_ms 和 uploaded_ms 使用 UTC Unix 毫秒。依次比较来源优先级、覆盖长度、结束时刻、点数、上传时刻，最后以轨迹 ID 升序确定。来源优先级依次为 operator_ephemeris、同级 tle 与 omm、spacex_optical、其他。

重建时先检查应用支持的轨迹角色、归属、格式、点数和时间区间，排除 hypothetical。可供工作节点读取的 candidate 或 definitive 多时刻轨迹优先。仅当缺少这类轨迹时使用单历元 catalog TLE 或 OMM。历史 OCM 仅读元数据，不新增或改写正文。选取参考不会触发任务，也无法证明覆盖当前时间、正文有效或已完成碰撞筛查。

结果中的 objects 是获选目标数，preliminary 是只有初筛根数的目标数，by_source 按来源统计，sample 最多列五个目标。insert 和 remove 按目录行计数，替换一条引用各计一次。指向同一对象的多条引用在重建后归为一条。

## TLE 和 OMM 编目轨迹导入

使用 `spacesafety ingest-tle --check` 离线预检。仅在 SQLite 临时表暂存，主库和轨迹库以只读模式打开。可加 `--limit N` 按 objects 行号选择前 N 个有 NORAD 的对象。N 必须为正整数。

`spacesafety ingest-tle` 会写入数据库，原 ingest:tle 命令转到同一 Rust 入口。按以下顺序选择数据。

1. 从 data/archive/space-track-gp 各日期目录选修改时间最新的 .tle，支持带或不带名称的双行。可同时使用 data/archive/spacebook-omm-json 最新 .json，接受数组或 data、value 包装。每个归档上限 80 MiB，OMM 单对象上限 64 KiB。输入损坏时整批退出。
2. 无 GP 归档时使用本机 space_track_gp 授权快照。仅导入有真实双行的目标。精简快照没有供应方完整 OMM 消息，不从数值字段推造 KVN。
3. 两者均无时，或显式指定 `--online`，使用 Space-Track 登录和单次 GP 同步，与 export-omm 共用账本和两小时间隔。--online 与 --check 互斥。同步成功后即使编目写入失败也不会回退配额或 GP 快照。

OMM 必须与双行的编号、历元及轨道参数一致。单独保存为 KVN，独立于 TLE。缺少匹配 OMM 时不删除旧 OMM。仅更新 catalog 记录，按对象和来源保留 ID，不覆盖较新历元。同一对象及来源有多个编目 ID 或所有权不一致时中止。正文、元数据和序列通过同一连接事务更新。分库使用 SPACE_SAFETY_DATA_DIR 或 SPACE_SAFETY_BASE_DB，轨迹库可用 SPACE_SAFETY_ORBIT_DB 指定。跨文件 WAL 模式下不保证断电原子性。授权轨迹仅供许可范围内使用。

输出中 targets、missing_tle 按目标计数，tle、omm 只计本次拟写或已写的轨迹。created、updated、older、unchanged 分别表示新增、更新、跳过旧历元和内容相同的轨迹条数。

## Space-Track OMM 导出

- `spacesafety export-omm --check` 只读本地 objects 的去重 NORAD 数和 GP 账本。无需登录，目标数不保证与供应方覆盖数相同。
- `spacesafety export-omm --validate` 会登录并实际刷新 GP 库，逐条验证 JSON 和 KVN，丢弃输出。与常规同步和导出共用两小时间隔及租约。需要文件时直接执行导出，两次调用无法连续取数。
- `spacesafety export-omm --out-dir DIR` 写入 starlink-omm.json 和 starlink-omm.kvn。省略参数使用 data 目录。保留 export:omm 命令入口。仅在授权范围内使用文件。

数据来自一次近十天、未衰减的 GP 查询。选中消息临时存于连接的 SQLite 临时表，按编号排序。JSON 数组中的每条对象保留供应方原文。KVN 沿用项目格式，保留历元小数位，创建时间缺省用历元，来源缺省用 18 SPCS。未经外部 CCSDS 一致性认证。拒绝 OCM 标记及嵌套字段。报告 targets、count、missing，零匹配时不覆盖文件。两份文件暂存后依次替换，替换错误时尝试恢复旧文件。中断或断电时无法保证成对更新，文件失败不会撤销已提交的 GP 同步。

按 [Space-Track 指南](https://www.space-track.org/documentation)，Decay 自上一次尝试起至少等待一天。首次完整读取，随后自上一次成功抓取的开始时间按消息历元增量更新。增量允许空响应数组。

## 本地 3LE 文件

在仓库根目录运行。命令只读数据库，不访问上游。可用 `cargo run --locked --release --manifest-path app/Cargo.toml --` 替换下面的 `spacesafety`。原 `npm run export:3le` 入口调用同一 Rust 命令。

```text
spacesafety export-3le --check
spacesafety export-3le --out ./data/selected-3le.txt
spacesafety export-3le --source space-track --check
```

- 默认读取 trajectories 中 state_source 为 tle 的原始 TLE，单库路径从 SPACE_SAFETY_DB 读取，默认 data/spacesafety.sqlite。设置 SPACE_SAFETY_BASE_DB 或 SPACE_SAFETY_DATA_DIR 时启用分库，文件名默认 spacesafety-base.sqlite 与 spacesafety-orbits.sqlite，可用 SPACE_SAFETY_ORBIT_DB 指定轨迹库。分库缺失时不会新建库。
- `--check` 只核对原文、根数校验和、轨道参数及排序键，输出数量、首尾编号和来源，不写导出文件。默认来源不加参数时写 data/starlink-3le.txt。使用 `--out FILE` 指定已存在目录中的文件，成功时会替换同名普通文件。避免指向其他业务文件。
- 授权用户可显式指定 `--source space-track` 并选择 `--check` 或 `--out FILE`，仅读取本地 space_track_gp 快照，核对 NORAD 与原始根数。请在受控位置使用导出结果。纯数值 GP 无原始双行时计入 tle_unavailable，不合成 TLE。单行缺失、损坏或无可导出记录时命令失败。两个来源不会自动混用。
- 按 NORAD 数值升序，同号按库内行号排序并保留各条。默认来源的原文上限为每条 4096 字节。输出保留根数行，统一 LF 换行，无名称时使用 0 和行内编号作为名称行。使用同一只读事务进行两遍读取，内存排序键每条 16 字节，正文逐条写同目录临时文件，全部成功后替换。校验不代表轨道在当前时刻有效。

## 本地 ITC 缓存导入

在已建表的 SQLite 库上通过 SPACE_SAFETY_DB 指定目标。每次只处理明确点名的一颗卫星。下面是只读预览，数字为示例。

```text
spacesafety itc-import ./data/ephemeris-cache STARLINK-12345
```

- 使用同一目录下的 MANIFEST.txt 和 STARLINK-12345.itc。两个文件各限 4 MiB。清单提供名称、NORAD 和原始交付文件名。前提是缓存由可信方按名称放置，ITC 正文自身不能证明目标身份。清单中的厂商时标仅作来源记录。UTC 起止时间取自 blend 正文，按步长逐点检查，最多 16,384 点。
- 默认以只读连接预览。追加 `--apply` 后用一个事务写入运营商、对象、轨迹、原文和来源，并更新活动目录。已有非 ITC 参考、相同起点不同正文、回退、覆盖结束提前、身份冲突均拒绝。活动正文和来源相同返回 reused。新建对象的半径记为 0 表示待核实，不推算 Pc。没有自动下载、排队或 OCM 写入。
- 单文件命令只处理运营商 blend 交付。以下 Rust 命令可独立使用，旧脚本的代理节点列表、并发开关和默认写入行为不适用于新命令。

```text
spacesafety fetch-ephemeris --manifest
spacesafety fetch-ephemeris --manifest --nodes 127.0.0.1:1080 --concurrency 1
spacesafety probe-manifest --local-only
spacesafety itc-batch --objects STARLINK-1,STARLINK-2 --local-only
spacesafety itc-batch --manifest 2
spacesafety itc-batch --all-local --apply
spacesafety itc-cache --batch 150
spacesafety itc-cache --after STARLINK-12345 --batch 200 --apply
```

- 清单下载复用公开同步台账和两小时刷新间隔。公开库优先使用 SPACE_SAFETY_BASE_DB，业务库使用 SPACE_SAFETY_DB。旧库缺少交付索引时需等下一次到期刷新。fetch-ephemeris 和联网 probe-manifest 只导出 MANIFEST.txt 到 SPACE_SAFETY_CACHE_DIR（默认 data/ephemeris-cache）。诊断只对照前十项已有历史文件的 OBJECT_DESIGNATOR，缺失时不下载 OCM。
- 三种批量选择互斥。--all-local 按业务库已有对象选取，仍可联网。--local-only 才会完全离线，读取同目录清单和按名称存放的 .itc。默认预览不写入业务轨迹，联网会更新公开索引。--apply 逐项提交，部分失败返回非零，已成功项保留。按 items 检查结果。清单交付时标不能用作轨迹起始时间。
- Rust 调用示例见 examples/manifest.rs。MCP inspect_starlink_manifest 只解析传入的清单文本，请求整行上限为 1 MiB。

### 清单代理与重试

fetch:ephemeris 对应 fetch-ephemeris。可选 --nodes 接受逗号分隔的 SOCKS5 主机名或 IPv4 地址和端口，目标域名由代理解析，不接受代理口令。指定节点后不会回退直连。只访问固定公开清单，最多依次尝试前四个节点，只有接收正文前发生传输失败或超时才切换。HTTP 拒绝、限流、重定向或清单校验失败不换节点。所有节点共用一次刷新记录。--concurrency 接受正整数，单份清单始终只发起一个在途请求。未指定节点沿用系统代理配置。

### 离线批量恢复

- itc-cache 对应 ingest:all。只读取 SPACE_SAFETY_CACHE_DIR 中已有的 STARLINK-数字.itc 常规文件和 MANIFEST.txt，按文件名字典序处理。itc-batch 对应 ingest:starlink。两个命令的目录和业务库配置均优先读取进程环境，再读 .env.local，默认使用 data/ephemeris-cache 和 data/spacesafety.sqlite。业务库必须已存在。
- 两个命令默认预览。itc-cache 使用 --apply 时逐条提交，--batch 是进度报告间隔，默认 150。进度写到标准错误，汇总 JSON 写到标准输出。遇错立即停止并返回非零，failure 列出首个失败项，remaining 包含失败项。恢复时使用上次正式执行的 last_completed 作为 --after 的值，空值从头开始。没有找到起始名称时拒绝执行。若目录或清单发生变化，从头核对，避免遗漏排序靠前的新增项。

## B1 离线资源与恢复验收

```text
cargo test --manifest-path app/Cargo.toml --locked --release --bin spacesafety itc::archive:: -- --nocapture --test-threads=1
```

依赖已缓存时可在双横线之前增加 `--offline`。兼容入口 `npm run accept:resources` 调用相同命令。运行合成 ITC、清单、导入、回读及只读恢复，不需真实数据或证书。子进程移除业务环境变量，禁止创建项目 HTTP 客户端。网络统计限应用请求。文件事件用于检查短暂出现的文件名，目录大小在每次导入后与轮末采样，恢复副本单独验收。峰值 RSS 是测量进程启动至该轮结束的系统高水位，平台无法取得峰值或监听失败时验收失败。预算与判据见 [轻量化计划](LIGHTWEIGHT-PLAN.md)。

## B2 回环 HTTPS、gRPC 与限流验收

在仓库根目录设置 `SS_TEST_PKI` 为隔离测试证书目录的绝对路径。使用 PEM 格式的 ca.crt、server.crt、server.key、client.crt 和 client.key。服务端证书须覆盖 localhost 和 127.0.0.1，客户端和服务端证书各自具备相应用途，签发方为测试 CA。无需提供 CA 私钥，禁止使用生产证书或把测试私钥提交到仓库。

```text
cargo test --manifest-path app/Cargo.toml --locked --release --all-features contracts -- --include-ignored --nocapture
```

已缓存编译依赖时可在双横线之前加 `--offline`。使用本机临时库和随机回环端口，启动实际 HTTPS 服务和独立本地调度进程。运行结果须包含 method_inventory 和 method_replay 两项通过，23 行方法分别输出 200 或 201 与 401。省略 `--include-ignored` 会跳过 HTTPS 和双向 TLS 进程联测。内置示例 TLE、地球定向和 OEM 仅供测试。测试重绑定模拟证书的运营商以核对跨用户权限。

同一命令还须通过 contracts_retry_after_disconnect_and_timeout 和 contracts_rate_limit_blocks_second_query。前者在回环 gRPC 上逐次核对断线重派、迟到结果、超时和第三次完成。后者要求两种限流回应均阻止下一次查询。method_replay 把 HTTPS 上传的 OEM 交给独立的 coordinate-stored 与 worker 进程，通过双向 TLS 回放，再验证源队列保持待处理，由本地调度器完成写入。两条路径各自核对结果。兼容入口 `npm run accept:contracts` 调用相同的 Cargo 命令。

## 轨道根数与预测

`MeanElements` 包含 NORAD 编号、UTC 历元、星历类型、倾角、升交点赤经、偏心率、近地点幅角、平近点角、每天平均圈数和 BSTAR。启用可选 `serde` 功能后能从 HTTP JSON 的 `gp` 字段反序列化。使用 `Orbit::from_gp(&elements)` 构造传播器，`at_utc` 接收 `chrono::DateTime<Utc>` 绝对时刻。

其他 Rust 项目可通过 `spacesafety-gp = { path = "../spacesafety/gp" }` 单独引入。输入为已解析的 `Elements`，也可用 `Elements::from_tle(Some(name), line1.as_bytes(), line2.as_bytes())` 解析带校验位的两行原文。

```rust
use spacesafety_gp::{Elements, Error, Frame, Orbit, State};

fn predict(elements: &Elements) -> Result<State, Error> {
    Orbit::new(elements)?.at(3_600_000, Frame::Eme2000)
}
```

`Orbit::at` 接受相对历元的毫秒偏移，范围 ±7 天。输出 UTC、坐标系、千米位置与千米每秒速度。使用 WGS-72 SGP4，按模型选择深空项。TEME 至 EME2000 使用 TT、IAU 1976/1980 岁差章动和 1994 春分点方程，将惯性速度按向量旋转。此路径与旧界面的简化旋转有数值差异。

### HTTPS 查询

在已登记的客户端证书下调用 `GET /api/v1/tle?norad_id=43877&source=celestrak&propagate=1&step_seconds=60`。也可传 `object_id`，同时给出时两者须对应。每次响应按请求时刻计算 `age_hours`，负数代表历元在未来。请先核实来源和龄期。

- `source=celestrak` 读取同步到现有库的 GP 快照。只返回 JSON，`tle` 为 null。未建表返回 503，缺少目标返回 404。原始国际编号保留各来源表示。
- `source=space-track` 先读取本地 space_track_gp，缺少目标才访问固定 HTTPS 地址。在线请求需要进程环境提供 SPACE_SAFETY_SPACETRACK_USER 和 SPACE_SAFETY_SPACETRACK_PASS。只在内存复用会话，单目标查询至少间隔 3 秒，重新登录至少间隔 10 分钟。登录和查询均计入共享预算。忙、冷却、额度耗尽或缺凭据返回 503，上游错误或校验失败返回 502。
- 省略来源时，JSON 选择本地历元较新的根数，同历元选 Space-Track。两边都没有目标且配置凭据时才查询线上。在线失败不会自动更换来源。`format=text` 或 `format=3le` 仅提供 Space-Track 根数，无传播结果。检查 source、epoch 和 age_hours，本地快照可能过期。
- `propagate` 为自根数历元起算的小时数，0 至 168。步长 1 至 3600 秒，精确到毫秒，默认 60 秒。含起点最多 10,081 个采样时刻，超限返回 400。JSON 只含成功点，检查 `failures` 和逐点时间。无协方差，不能据此推断碰撞概率，也不能把从旧历元起算的七天当作未来七天。

## 瞬时轨道根数

核心库的 `State::orbital_elements() -> Result<OrbitalElements>` 接收 EME2000 位置（km）与速度（km/s），按二体关系返回半长轴、半长轴高度、径向高度、偏心率、倾角、升交点赤经、近地点幅角、平近点角与周期（秒）。高度字段参考 6378.137 km。角度使用度，偏心率或倾角正弦不超过 1e-10 时对应未定义角度返回 None。拒绝超出传播域、径向、抛物线及双曲线状态。瞬时根数与 GP 平均根数的定义不同。

```rust
use spacesafety::State;
let state = State { r: [6900., 0., 0.], v: [0., 5.3, 5.4] };
let elements = state.orbital_elements()?;
assert!(elements.period_s > 0.);
# Ok::<(), spacesafety::Error>(())
```

## 本地只读网页预览

设置 `SPACE_SAFETY_DB` 指向已有公开同步表的 SQLite 库，然后运行

```text
cargo run --release --locked --manifest-path app/Cargo.toml --features http -- serve-web
```

访问 [本机预览](http://127.0.0.1:3001/)。只绑定 IPv4 回环，Host 限定 127.0.0.1 或 localhost 的 3001 端口。只提供 GET 页面与内置样式、图像，未挂载 API。网页进程只读既有数据库，不启动同步。缺少 public_index 时先按已有流程同步公共来源。

#### 低轨地球覆盖

`spacesafety leo-coverage` 只读公开数据库，汇总与匿名 `/globe?scope=leo` 同一查询范围的结果，可在不启用 http 的构建中运行。它不返回位置数组。instant_utc 取 EOP 最后实测日期零时前一秒，需要相邻实测记录。缺少 EOP 时命令报错，页面提示不可用。此时不能用零填充。

- counts.total 统计公开 SATCAT 中地心 EA、类型 ORB、无衰减日期、有效高度对且远地点低于 2000 km 的编号。classes 按载荷、碎片、火箭体和未知分组。页面搜索按匹配后的编号统计。
- 每个编号只归入一项。projected 表示在该时刻通过 SGP4 和地固转换，missing_gp 表示没有对应根数记录，outside_window 表示根数历元与展示时刻相差超过七日，failed 包括历元解析、根数校验和推算错误。future_epoch 表示可解析候选的历元均晚于本次查询截止时刻 as_of_utc。五项合计等于 total。存在记录但格式错误不计为缺失。覆盖不能证明根数精度、目标工作状态或交会筛查完整性。
- as_of_utc 取扫描开始前的系统 UTC。展示时刻 instant_utc 由 EOP 决定。满足 instant_utc < 根数历元 ≤ as_of_utc 且成功推算的位置计入 back_propagated。这是 projected 的子集，不再加到总数。历元是轨道根数的参考时刻，不能据此推断实际观测时间。
- 证书区额外排除 Space-Track 报告衰减的编号。仅有 Space-Track 编目时，采用无衰减日期、有效低轨高度的补充候选，单列其数量。该来源没有公开 ORB 标记。全部 GP 模式仍按有根数的编号并集展示，与低轨编目分母不同。

#### [轨道分布](http://127.0.0.1:3001/statistics) 与 [LEO 筛选](http://127.0.0.1:3001/browse?regime=LEO&orbits=1)

核心库 `spacesafety::catalogue` 提供 Heights、Regime、ObjectClass 和 family。高度单位 km。非有限、负高度、倒置区间和零远地点归入 UNKNOWN。沿用项目显示分组，远地点小于 2000 为 LEO，近地点小于 2000 且远地点达到该值为 HEO，近地点介于 2000 至 35000（含）为 MEO，更高为 GEO。HEO 表示跨界，GEO 不证明同步。名称系列包括相关碎片，不能推断运营方、用途或可机动性。

两个页面按当前筛选汇总。空条件包含历史。匿名页只使用公开索引，以 NORAD 去重，SATCAT 地心 EA 记录提供高度与类别。在轨条件要求 EA、ORB 且无再入日期。仅有名称或 GP 的记录仍计入总数，不估算高度。证书服务有宽表时按编号合并 catalogue_wide 和 object_classification，仅统计交集，缺分类表返回 503。该模式使用已有分类和 Space-Track 再入日期，单列无再入记录数。质量优先 DISCOS，其次 Spacebook，仅统计有限正数，单位 kg。

| 参数 | 说明 |
|---|---|
| `q` | 名称子串或完整 NORAD 编号 |
| `regime`、`objectClass` | LEO、MEO、GEO、HEO、GTO、UNKNOWN 与 PAYLOAD、DEBRIS、ROCKET BODY、UNKNOWN |
| `country`、`constellation`、`purpose`、`classDetail`、`launchYear` | 精确匹配。发射年为四位数字。UNKNOWN 代表缺失 |
| `orbits=1` | 按页面标注的在轨或无再入记录条件过滤 |
| `page` | /browse 按 NORAD 升序，每页 50 条，从 1 开始 |

分布显示每维前 12 项，占比以当前结果总数为分母，交叉表按行前 12 项。筛选下拉最多显示 400 个候选并保留当前选择，数量仅去掉本维限制。一次请求内主库使用同一读事务，授权宽表为独立只读快照。两库更新没有跨库原子保证。页面不创建分类表或落盘缓存。

#### [多源目录比对](http://127.0.0.1:3001/catalogue)

在目录卡片选择来源比对，或打开 `/catalogue/{norad}`。只接受正整数编号。匿名页按编号读取主库 SATCAT、GP、Starlink 清单，忽略共享偏好，不打开五源宽表。证书服务同路径与 `GET /api/v1/catalogue/{norad}` 使用相同的来源和偏好，亦可从注册目标进入。已指定的宽表无法打开时返回 503，未找到目标返回 404。页面无写操作，修改偏好仍需授权 PATCH。

三个分组统计有值字段数，分母合计 26。摘要列出差异字段，组内差异优先，完全缺失的组默认折叠。页面只列出至少为该目标提供一个值的来源，API 保留全部来源键。来源值不统一历元或精度，差异数量不能用于判断风险。GP 历元属于单条根数，接收时间是整份来源的最近成功接收时间。两者均以 UTC 显示。偏好来源缺值时仍显示偏好名称，以实际采用栏为准。

#### [空间环境](http://127.0.0.1:3001/environment)

两组数据分别以 UTC 当日和各自 `environment_snapshot.last_observed` 中的较早者为上限。更新时间为快照导入时间。距今天数按 UTC 日期计算，超过 2 天按同步器规则提示过期。缺失天数只计算首末有效日期之间未纳入统计的日期，展开可查最近 50 个缺失区间。无快照或无合格记录时显示不可用。

- [CelesTrak 空间天气字段](https://celestrak.org/SpaceData/SpaceWx-format.php)与本地 `environment_driver` 的 OBS 标记共同确定观测范围。日表与曲线按最后有效日回溯 30 个日历日。F10.7 为实测射电通量，单位 sfu。调整到 1 AU 的居中 81 日均值可能含预报。Kp 三小时值与日合计按源字段的十分位编码除以十，ap 三小时值和日均 Ap 保留源值。缺项显示破折号，图线不跨越缺日。
- [CelesTrak 地球定向字段](https://celestrak.org/SpaceData/EOP-format.php)按 MJD 转换为 UTC 日期。X、Y 以角秒显示，UT1−UTC 与 LOD 以秒显示。坐标变换仍由 Rust 计算路径按轨迹时间查询 EOP。网页不修改传播模型，也不依据指标生成碰撞概率。

#### 其他公开页面

- [编目发射组](http://127.0.0.1:3001/launches) 依照 [CelesTrak SATCAT 字段](https://celestrak.org/satcat/satcat-format.php) 的国际编号前缀 YYYY-NNN 归组。纳入有 1 至 3 个大写字母后缀、序号非零、发射日期有效且不晚于 UTC 当日的条目。按编号年份统计。组内日期不一致时列出日期范围，名称为一条代表性编目记录。按源分类列出 PAY、R/B、DEB，其他类别只计入总数。不能据此推算发射尝试总数或成功率。
- `/launches?year=1998&q=25544` 可按编号年份及 NORAD、国际编号或名称检索。命中任一成员时仍展示整组数量。`/launches/1998-067?page=2` 展示组内成员及目录链接。列表和明细每页 20 条。页面读取既有数据库，不拉取轨迹文件。

- [再入监测](http://127.0.0.1:3001/reentry) 仅读取 CelesTrak SATCAT 中中心代码 EA、日期有效且不晚于 UTC 当日的 DECAY_DATE。保留日期精度，不推断落点。两种再入页面均可通过 `?year=2025&q=STARLINK&page=2` 筛选历史，每页 20 个目标。年度图按全部历史统计，显示最近 5 个有记录的年份，可展开至 20 个，选择年份会重置名称和页码。

- 首页显示 public_index 去重条数、ct_gp 条数、具有正式 ITC 轨迹的不同编号数。轨迹计数不判断时效。SatNOGS、NOAA GOES 最新样本以 UTC 标时，超过 30 分钟会提示。来源同步时间可展开。
- `/catalogue?q=25544&page=1` 按完整编号或名称子串查询，每页 20 条。默认覆盖 public_index，`tracked=gp` 仅列 GP，`tracked=1` 仅列有正式 ITC 的目标。每个编号优先显示覆盖截止最晚的轨迹。`view=list` 切换列表。GP 条目可展开根数。
- `/trajectories/{id}` 仅展示 itc_origins 关联的正式 ITC。按 ID 读取单条，沿用 4 MiB 和 16,384 点上限，校验时间、步长和点数。默认 Alt 预报高度沿用公开站近似值，即地心距离减 6371 km。SMA 为半长轴减 6378.137 km。二者均不表示精确地表高度。另可选 `?metric=Inc`、Ecc、RAAN、AoP、MA。缺失角度或环绕处断线，横轴为预报覆盖时间。只读预览不提供原始文件、私有记录或 CDM 明细。
- `/#observations` 展开最多 25 条 SatNOGS 接收记录，可按原始观测 ID 查看来源。GOES 0.1–0.8 nm 通量按 nW/m² 展示，24 小时窗口截止于最新有效样本。相邻测量间隔超过一分钟或卫星变化时曲线断开，最多 1,440 个样本。单来源快照超过 512 KiB、缺失或无法解析时显示暂无观测。检查时间晚于最后成功接收时间时标明沿用旧数据，检查可能还在执行。
- `/screening/socrates?page=1` 按预计接近时间升序展示未来公开记录，`?upcoming=0` 包含历史预测。保留相对速度至少 1 km/s 且存在预计距离的条目。来源标明 sample 时显示样本提示。该列表不能用于直接下达避碰指令。
- 本地筛查仅展示汇总。已检查对数按完成任务的两个轨迹 ID 去重，交换顺序只计一次。事件数取本地 events 表总行数，两个指标均未限定到当前时段。零事件不代表所有空间物体均无风险。
- 在顶部选择语言、明暗模式、配色并应用。偏好保存到带 ss_ 前缀的本机 Cookie。VI 资源来自项目现有图标、CSS 和六套预设，翻译摘自现有公共词表。升级 VI 时需同时核对 `app/src/http/web` 内的静态资源。

## 多星座位置快照

打开[星座分布](http://127.0.0.1:3001/globe)。默认 `scope=leo` 仅含 SATCAT 地心 LEO 目标，`scope=all` 包含本地全部 GP 候选。`q` 支持 GP 名称子串或完整 NORAD 编号。示例为 [/globe?scope=all&q=ONEWEB](http://127.0.0.1:3001/globe?scope=all&q=ONEWEB)。点选三维目标或使用滑块，再点击 NORAD 编号查看详情。

地球优先在请求时刻以 SGP4 推算位置。实测地球定向未覆盖当前时刻时，仅显示层可以读取本机 `data/archive/spacebook-eop` 的最新归档。必须与本机下载记录的 SHA‑256 相符，发布时间不超过四天。验证预报序列，使用 CelesTrak 实测末日作交叉检查。两者可能有共同上游。失败时退回最后实测日零点前一秒，缺少相邻观测时停止显示。CLI 覆盖统计、坐标转换、历史回测和筛查继续只用实测 EOP。

根数与起算时刻相差超过七天或晚于系统时间时跳过。主源缺失或历元不合格时允许用身份匹配的 Spacebook OMM 整组补位。上限 50,000 个候选，超出页面预算请缩小搜索。二维静态图以地心经纬度每度一格显示有目标的区域。

当前时刻且不超过 38,000 个可显示目标时，交互视图接收整米地固位置和厘米每秒的惯性系速度。浏览器 Rust 模块以二体加 J2 模型积分，步长最多 10 秒，地球按固定角速度自转。可见时每秒更新，按地心距减 6371 km 估算高度。暂停后继续会追至当前时间，五分钟后停止，点击刷新位置可重新请求。手动刷新会重置相机和目标。标记仅供浏览，任何时刻均不表示实测位置或相遇地点。此页与回放共用下述可选浏览器资源。

## 公开 ITC 轨迹回放

在 [公开轨迹目录](http://127.0.0.1:3001/catalogue?tracked=1) 选择一条轨迹，从详情页进入 `/replay/{id}`。仅回环服务中的已登记 definitive ITC 可以回放。坐标使用相邻两日的已观测 EOP 从 EME2000 转换到 ITRF。若缺观测、时间倒序或相邻点超过 120 秒，不显示推测位置。回放从首点开始，最多 120 分钟、121 点。UTC、球形近似高度和地固位置仅作可视化，不能代替碰撞概率、实测跟踪或指令依据。

默认 http 构建保留静态经纬图。交互构建使用独立的 viewer 包，根库不依赖 Bevy。先安装 wasm32-unknown-unknown 目标及 wasm-bindgen-cli 0.2.129。把 [SpaceEyes 源码归档](https://codeload.github.com/spacelibres/spaceeyes/tar.gz/7abf098a95a49bcb52e322ffe4b857652591da42) 保存为仓库外的 ../spaceeyes.tar.gz。以下命令在仓库根目录执行。首次运行会校验归档 SHA-256 并提取 47 个文件到 `target/spaceeyes-7abf098a`，仅含 Rust 源码、清单和 MIT 许可。已有缓存时只核对该目录，不读取归档。删除此目录或执行 cargo clean 后需重新提供归档。

```powershell
cargo run --release --locked --manifest-path tools/release/Cargo.toml -- viewer-build ../spaceeyes.tar.gz
$env:SPACE_SAFETY_WEB_ASSETS = '1'
cargo run --release --locked --manifest-path app/Cargo.toml --features http -- serve-web
```

后续构建可省略归档。若 Cargo 依赖已缓存，将 `CARGO_NET_OFFLINE` 设为 `true` 后执行同一命令即可离线构建。遇到源码、许可或多余文件校验错误时保留旧目录，检查后移开该目录再用原归档重建。工具依次生成地球与模型绑定，单个 Wasm 上限分别为 2.5 MiB 和 512 KiB，全部通过后才替换 `target/viewer`。地球绑定包含 SpaceEyes MIT 声明。更新已运行的服务还需重新构建并启动 Rust 应用。

SpaceEyes 0.0.106 的 bevy-runtime 模块通过 create_headless_app 创建三维场景。用相邻已观测 EOP 的旋转矩阵把 ITRF 米换到地心、ICRF 轴向的千米，UTC 经 Hifitime 转 TDB。按原样本时刻取 Bevy Transform，回到地固视角做正交投影。SpaceSafety Rust 光栅绘制使用 VI 色板和 [Natural Earth 陆地轮廓 v5.1.2](https://github.com/nvkelso/natural-earth-vector/blob/v5.1.2/geojson/ne_110m_land.geojson)。地球为球形示意，点大小仅用于选择。显示精度不参与碰撞计算。未启用完整的 browser-render 或外部纹理。

拖动旋转、滚轮缩放、双击回到目标、单击选星。ITC 回放以 120 倍速选择不晚于目标时刻的样本。支持滑块、键盘和逐点前后移动。场景失败保留二维交互，时钟 Wasm 不可用保留静态图。运行无需 Node 或外部地图服务。测试源码归档时将 SS_TEST_SPACEEYES 设为该文件的绝对路径。

升级需核对上游提交及归档、同步更新 Rust 提取器、viewer 清单与锁文件，重验时钟、坐标、遮挡和交互。只变更视觉层不会替换 SpaceSafety 计算库的 SpaceEnv 版本。

## 证书、成员与反馈

Rust HTTPS 工作区提供 `/keys` 和 `/users`。注册的客户端证书只能查看所属运营方的凭据。只有在已开启写入的服务中，启用 SPACE_SAFETY_ADMIN 并固定 SPACE_SAFETY_ADMIN_FINGERPRINT 的管理员证书才能跨运营方查看。只读服务不启用这个例外。页面本身没有签发、修改和撤销操作，写入模式仍沿用通用的上次访问时间更新逻辑。

每页最多 20 条。成员按运营方 ID 分组，以证书条数计算人数，同一人多张证书会重复计数。状态只反映数据库撤销记录，不能代替有效期检查。证书页与成员页分别显示 SHA-256 的前 24 和 16 个字符，不能用截短值进行认证。3001 回环服务不挂载这两个页面。上述隔离只适用于新版 Rust 服务。

从文档导航进入 `/feedback`。SPACE_SAFETY_CONTACT_EMAIL 应为可公开的服务邮箱，回环页也会显示。支持常规 ASCII 单邮箱和加号别名。缺省或不符合格式时显示未配置。页面不提交报告，点击邮件链接可打开本机邮件客户端。请勿提供密钥、证书、星历原文和个人资料。

## 本地文档中心

启用 http 后从 [回环文档首页](http://127.0.0.1:3001/docs) 进入，或在证书工作区使用相同路径。回环服务只展示说明，不代理业务请求。业务示例须指向 HTTPS 服务，写入要显式启用 `serve-api --write` 并满足对应权限。

- `/docs/start/quick-start` 与 `/docs/quick-start` 展示同一篇文章。导航来自 content/docs/nav.json。正文随 Rust 构建打包，缺少对应语言时显示英文和回退提示。
- `/docs/api` 按分组列出 25 条共享接口和 2 条 Rust 扩展。共享契约放在 content/docs/endpoints.json，Rust 独有条目放在 content/docs/rust-endpoints.json。新增接口时同步更新契约和遍历测试。
- `/docs/api/screening-progress` 解释轨迹所属运营方可见的进度。结果尚不可用时 cdms 为 null，不能据此认定安全。`/docs/api/catalogue-detail` 解释编目字段的来源比较。

## 模型匹配与文件读取

使用启用 http 功能的 Rust CLI，设置 SPACE_SAFETY_DB 指向已有数据库。在仓库根目录执行以下命令。第一条只刷新 NASA 目录，后两条分别按 /models 中的 ID 获取单个模型和预览。

```text
spacesafety sync-models
spacesafety sync-models --mesh "nasa:3D Models/Hubble Space Telescope (A)/Hubble Space Telescope (A).glb"
spacesafety sync-models --preview "nasa:3D Models/Hubble Space Telescope (A)/Hubble Space Telescope (A).glb"
```

交互构建中，已登记的本地 NASA GLB 可以在 [模型目录](http://127.0.0.1:3001/models?q=Hubble) 展开。对 [低轨目标](http://127.0.0.1:3001/globe?q=20580)，只有未再入的 CelesTrak 载荷才参与建议。对照本地模型名的完整字母数字串或 3 到 6 位首字母，排除重名和多个候选。建议只是外观参考，不构成身份确认。点击展开前不获取 GLB 和模型 Wasm，关闭或切换时释放实例。用拖动、方向键旋转，滚轮或加减键缩放，重置可回到初始视角。

viewer 的 mesh 特性使用 draco-core 2.6.0 和 png 0.18。支持单一内嵌缓冲、Draco 三角形、浮点位置与法线、可选 UV0 和内嵌 PNG 基色。未实现通用 glTF 播放器、动画、PBR 或卫星真实姿态。最多 4 MiB 文件、512 KiB JSON、256 个节点、32 组网格、10 万点、10 万三角形、32 MiB 纹理输出、1024×1024 像素；不兼容时保留原图与下载。方向和缩放只改变展示。测试前设置 SS_TEST_GLB 指向本地哈勃 A 文件，执行 cargo test --release --locked --all-features --manifest-path viewer/Cargo.toml -- --include-ignored。

每次刷新读取 NASA-3D-Resources 的 master 提交和完整树。单件下载固定该提交，限 4 MiB，按 URL 摘要命名到 data/models/nasa。检查长度与文件头后复用，不做自动清理。版本改变后旧文件可能失去目录关联。文件头检查不能保证模型内容安全或目标身份准确，禁止用模型尺寸推导碰撞半径。

回环 /models?q=Hubble&page=1 每页 20 条，仅列 NASA，预览和下载只读取已登记本地文件。证书工作区另支持 source=spacebook 的已有目录。既有 HTTPS 模型文件接口仍公开，data/models 下不得保存私有文件。

Rust 回环 HTTPS 服务提供以下公开 GET 与 HEAD 入口。请求使用独立的共享限流额度，不需要客户端证书。模型仅供可视化，匹配结果不能作为目标身份、尺寸或碰撞半径的依据。

- `/api/models/match?name=ISS%20%28ZARYA%29` 读取主库 `model_asset`，不联网。名称去除首尾空白后要求 1 至 512 字节。先比较规范化名称，再按包含关系、长词和 3 至 5 个大写字母的缩写评分。同分保留首条。排除纯数字、短于三个字符的名称、DEB 和 UNKNOWN。返回 `{"match":{"name":"…","url":"/api/models/…"}}` 或 `{"match":null}`。目录未建或最佳候选未下载时附 note。不会用低分候选替代缺失的最佳匹配。
- `/api/models/{path}` 与 `/models/{path}` 从服务工作目录下的 `data/models` 读取普通文件。仅支持 glb、gltf、png、jpg、jpeg、webp。路径分段解码，拒绝目录回退、内嵌路径分隔符、符号链接及 Windows 重解析点。模型目录仅应由受信任的同步程序维护。路径非法返回 400，文件缺失返回 404。
- 文件响应含 MIME 和 Content-Length。GET 每次从磁盘最多读取 64 KiB，HEAD 无正文。成功文件响应可缓存 86400 秒，匹配结果和错误使用 no-store。浏览器可直接访问模型目录中允许类型的文件，请勿在其中放置私有数据。

## 浏览器表格下载

沿用旧站公开下载范围，回环 HTTPS 上的 `GET /api/export` 和对应 HEAD 无需客户端证书。所有下载共享独立限流额度，使用只读连接。不要将该路径代理到不允许公开对象目录的网络。运营商联系人、凭据、轨迹和内部事件不在导出列内。其他 API 的身份检查保持不变。

|查询|筛选和排序|返回上限|
|---|---|---|
|`?what=objects&format=csv`（默认）|`alive=true` 或 `false`、`name` 子串、`norad`，按名称和 ID 升序|50000|
|`?what=catalogue&format=json`|`q` 匹配当前显示名称、`norad`，按编号升序。支持宽表或主库公开快照|1000|
|`?what=conjunctions&format=json`|`upcoming=1` 只保留未来交会。仅使用 Space-Track 已发布 CDM。未来优先，然后按概率降序、TCA 升序|50000|

每类均支持 csv 和 json。无效格式、类别、NORAD 或 alive 返回 400，缺少所需目录或公开交会表返回 503。目录响应头 `X-Matched-Rows` 和 `X-Returned-Rows` 对应 JSON 的 matched 与 returned。其他两类 JSON 的 count 仅表示实际返回数。响应超过 34 MiB 整体返回 413。

CSV 带 UTF-8 BOM、CRLF 和附件名。可能被表格软件解释为公式的文本加单引号，JSON 保留原始文本。对象 CSV 的 `hard_body_radius_km` 以千米计，旧版误填米值。JSON `hardBodyRadius` 与目录 CSV `hard_body_radius_m` 仍以米计。公开交会按无序目标对及相邻 TCA 间隔不超过 60 秒合并，使用最新消息，缺失概率为 null，风险等级为 unknown。

## 多来源目录

使用已登记的客户端证书访问 Rust HTTPS 服务。首次访问目录时选择数据后端，切换配置或新建宽表后需重启服务。

- 配置 `SPACE_SAFETY_WIDE_DB` 或默认的 `data/catalogue-wide.sqlite` 存在时使用旧宽表。显式指定的文件缺失时返回 503，不会新建文件或改写主库偏好。兼容 spacetrack、spacebook、discos、keeptrack 和 sbsup。选择写入对应的 `__chosen` 列，旧版工具重建宽表会重置这些值。
- 无宽表时，公开来源标识为 satcat、gp、manifest。证书工作区还可读取 spacetrack（Space-Track SATCAT）、stgp（Space-Track GP 名称与历元）、discos 和 keeptrack。按上述顺序回退，倾角优先 CelesTrak GP。缺失值保留 null。指定有效来源才会创建 catalogue_choice，每个目标每个已选字段至多一行，清空时删除对应行。展示偏好不影响轨道筛查。只有身份明确的正编号参与合并，同一供应方出现多个对应记录时跳过该供应方。不会将发射质量当作当前质量，也不把预计再入日期当作已确认再入。
- 证书服务 `GET /api/v1/catalogue/export?format=json&q=ONEWEB` 支持 CSV 和 JSON，使用与详情相同的来源和名称偏好，最多 1000 条。可按 norad 精确过滤。该路径要求有效客户端证书，匿名 `/api/export` 不读取新增的供应方表。旧部署配置的独立宽表仍按原有下载授权边界处理，请核对该文件是否允许公开。
- 在没有独立宽表的工作区，`/browse` 和 `/statistics` 按编号合并本机来源。名称按偏好显示，统计分类取源表，不受个人偏好影响。高度优先使用 CelesTrak SATCAT 同一行的近远地点，缺整条记录时才用 Space-Track SATCAT。只有 CelesTrak 明确标为地心 ORB 且两份编目均没有再入日期的目标才计入在轨。质量只取 DISCOS 有限正值。
- `sync-space-track --only decay` 读取授权再入消息。[Decay 模型](https://www.space-track.org/basicspacedata/modeldef/class/decay/format/html) 的 DECAY_EPOCH 是可空文本，区别于 [TIP 模型](https://www.space-track.org/basicspacedata/modeldef/class/tip/format/html) 的非空日期时间。Rust 接受有效的 YYYY-MM-DD、精确到分钟的 UTC 时间和完整 UTC 时间。只有日期或分钟时保留原精度，显式 JSON null 在旧库非空列保存为空串，表示时间未知。缺字段、空白字符串、日历错误或无法构成消息键时整批回滚。TIP 及消息修订时间仍要求完整时间。
- Decay 额外允许 `YYYY-MM-DD H:MM:SS` 和相同写法带 Z，按 UTC 补齐小时首位，仍验证日历和时分秒。[历史显示样本](https://www.cnes-geipan.fr/sites/default/files/Space-Track.pdf#page=1) 有这类写法，当前真实 JSON 是否使用仍待验证。TIP 和 MSG_EPOCH 沿用原校验。
- Decay 记录校验失败仍整批回滚。保留首个 `location.record` 和 `location.field`，另以 `decay_issues` 报告同一响应内的匿名计数。scanned 从首个错误开始，包含后续有效记录，最多 200,000 条。array_end 仅表示已读到数组末尾，达到限额或数据截断时为 false。counts 每条错误记录只计第一项，合计不超过 scanned。分类用于区分缺键、空白、非文本、日历、时区等异常，不能用来推定时间值。后续行只校验，不写暂存表。不会记录样本原文或额外发起请求。
- 成功结果 `decay_precision` 中的 day、minute、timestamp、unknown 分别为本批按编号和消息时刻合并后的日期、分钟、完整时间和未知数量，合计与 processed 对应。计数针对传入消息，不是新增对象数。相同键优先保留历史消息，同类修订的未知时间不能覆盖已知时间。授权历史页按编号读取截至查询时已发布的最新 Historical 消息，再排除未知与未来再入时间。公开页面仍只读取公开编目。
- Rust 的 `sync-space-track --only gp` 请求未再入、近 10 天的 GP JSON，流式读取上限 64 MiB。缺少有效原始 TLE 的记录仍须通过 OMM 校验，成功结果的 `tle_unavailable` 统计这类目标。TLE 接口不会由数值反推两行。授权地球优先读取与本地 GP 编号及历元一致的数值根数，旧库兼容原始两行。展示窗仍为 7 天。
- 证书服务 `/globe` 使用本机 CelesTrak 和 Space-Track GP。先排除晚于本次系统截止时刻的历元，再排除与展示时刻相差超过七天的根数。在剩余候选中选择较新历元，同历元采用 Space-Track。有过窗候选且其他候选均为未来历元时计入 outside_window。无候选合格时不绘制。分别列出两源成功绘制数量。地球视图不读取宽表偏好，独立宽表缺少对应编号时详情可能不可用。匿名地球只查询公开表。两种视图使用上述地球显示时刻策略，主源历元不合格时可用身份匹配的 Spacebook OMM 补位。

`GET /api/v1/catalogue/44714` 返回 `catalogue`、`norad_id`、`fields`、`gp_epoch` 和 `received_ms`。后两者分别表示 GP 历元和每个公开来源最近成功接收的 UTC Unix 毫秒，未知时不补当前时间。每个字段含 `values`、`chosen`、`effective_source`、`value` 与 `disagrees`。比较排除缺失值和空白，保留数值零。指定来源暂时缺失时保留选择，按字段优先级回退，来源恢复后再采用。

`PATCH /api/v1/catalogue/choice` 需要 `serve-api --write`，请求体上限 4096 字节。例如单库模式下发送 `{"norad_id":44714,"field":"name","source":"gp"}`。显式传 `"source":null` 恢复默认。未知目标返回 404，错误字段、错误来源或单库来源没有该值返回 400。旧宽表沿用允许预选缺值来源的行为。选择由所有已授权调用者共享，仅用于目录展示，不会修改 GP、运营方对象、原始轨迹或筛查参数。

## 工作节点批量读取

`serve-api` 的 `POST /api/internal/trajectory/batch` 在只读和写入模式下都使用只读连接。仅监听回环地址。独立于运营商凭据，默认关闭。工作节点能按 ID 跨运营商读取原文，只应将专用客户端证书和随机令牌交给受信任的计算节点。

- 服务端设置 `SPACE_SAFETY_WORKER_FINGERPRINT` 为受信客户端叶证书 DER 的 SHA-256 十六进制指纹（64 位），并设置 `SPACE_SAFETY_WORKER_TOKEN`。客户端通过 mTLS 和单个 `x-worker-token` 请求头认证。撤销时移除配置并重启服务。未提供证书返回 401，缺配置、错误指纹、无效或重复令牌返回 403。
- 请求体如 `{"ids":["a","b"]}`。只接受 ids，最多 64 项，每项 1 至 128 字节且不能全为空白。无效输入返回 400。请求体上限 16 KiB，响应 JSON 上限 34 MiB。超限返回 413，调用方应拆分批次，单文件仍超限时停止重试。每次计 10 个限流单位。
- `trajectories` 按首次出现排列，跳过不存在或缺文件的 ID。调用方需核对返回 ID 后再计算。每项包含 id、object_id、object_name、hard_body_radius_km、state_source、format、has_covariance 和 file。半径由米换算至千米。
- 非空请求还返回 `companions`，以主轨迹 ID 为键。仅返回同对象同运营商的直接伴随文件。缺失、错配、自引用或已列为主轨迹时值为 null。历史 OCM 可读，禁止上传。本接口不写缓存，不触发筛查。

## 目录分类接口

根库 `spacesafety::catalogue` 提供借用输入的 Evidence 和返回值 Classification。调用方先选择同一来源、同一目标的地球中心高度对。缺少高度时使用 None。stated_orbit 可传入 GCAT 声明。分类结果保留轨道依据和目标类型来源，未能识别时分别返回 Unknown 与 None。

```rust
use spacesafety::catalogue::{Evidence, Heights, Regime, RegimeBasis};

let group = Evidence {
    heights: Some(Heights { perigee_km: 420.0, apogee_km: 460.0 }),
    celestrak: "DEB",
    ..Evidence::default()
}.classify();
assert_eq!((group.regime, group.basis), (Regime::Leo, RegimeBasis::Computed));
```

多源数据库统计与兼容表写入见[公开同步计划](PUBLIC-SYNC.md)。根库不需要 SQLite。

## 公开 SATCAT 小样本与 MCP

`spacesafety satcat-sample 25544 5` 只读当前基础库 ct_satcat，按输入顺序返回已找到的记录及单独的 missing 列表。传入 1 至 256 个不同的正 u32 编号。把响应中的 result 原样传给 MCP 工具 `classify_satcat`。下列人工样本未提供本地接收时间。

```json
{"source":"celestrak_satcat","snapshot_received_ms":null,"missing":[2],"records":[{"norad_id":1,"kind":"DEB","center":"EA","orbit_type":"ORB","decay_date":"","perigee_km":400,"apogee_km":550}]}
```

保留接收时间（UTC Unix 毫秒）及缺失编号。每条返回历史高度分组 regime、依据 regime_basis、名称家族、目标类别和 leo_status。示例有一条 included 碎片，编号 2 未找到。空 decay_date 表示来源未报告衰减。缺日期字段会报错，缺高度保留未知。接收时刻无法证明轨道历元或工作状态。classify_satcat 不读取路径、凭据、数据库或网络。核心接口为 `spacesafety::catalogue::SatcatEntry::classify` 与 `leo_status`，判定结果使用 LeoStatus 枚举。

### 四站逐字段核对

Rust 库的 `Object::agreement(key, left, right)` 接收该字段的两个候选下标。无效、排除或同站的候选返回 None。其余返回 `Agreement::Identical` 或 `Agreement::Classified(Difference)`。整组差异仍使用 `Object::difference`。

`spacesafety catalogue-compare --union [--leo]` 输出 JSON。universe 为联合编目对象数，objects 为本范围对象数。fields 的 pairs 仅列双方都支持的语义字段。common = same + needs_review，same = identical + equivalent。equivalent 包括同日及十进制等值。difference_counts 汇总所有文本差异。fraction = same / common，无共同样本时为 null。review 仅在共同样本至少 100 且一致率低于 95% 时标记。历元未知时轨道参数差异仍需核查。

`npm run --silent catalogue:compare -- --union --leo` 是同一命令的兼容入口。不加 --union 时使用十表诊断模式，保留原 Rust 表级范围。旧六表文本输出已退役。

### 低轨载荷的补全候选

`spacesafety supplement-candidates --leo --any-name --fields manufacturer,bus,shape,hbr_mean_m --limit 20` 只读基础库。按合并后的选值逐项检查，包含其他站可提供的数据。仅纳入公开 SATCAT 判定为在轨低轨且联合结果无再入日期的 PAYLOAD。碎片单列，conflicting_decay 统计低轨范围内所有类别与再入记录的冲突。缺表与来源状态见 tables，缺失只表示当前快照没有可选值。

不指定 --fields 时检查制造商、平台、质量和形状。此时 mass_group 为真，只有 mass_kg、adopted_mass_kg、gcat_mass_kg 都无有效值才计质量缺口。它只决定是否还需查找资料，不混用质量数值。明确指定 --fields 时按登记的投影键逐个判断，包括仅由 DISCOS 提供的 mass_kg。

counts.by_field 是逐字段缺口数，with_gaps 是去重目标数，eligible 是名称过滤后数量。默认沿用历史项目名匹配名单，--any-name 覆盖全部载荷。优先发射后 3 至 60 个月且接近 18 个月的对象，未知日期排最后。--limit 默认 200，最大 10000，0 仅统计。候选清单含授权来源信息，限本地使用。--out 只允许新建 .json 数组，不自动抓取或写回。

兼容脚本 supplement:candidates 调用同一 Rust 命令。历史模式用 --wide，保留原宽表的缺口、名单与碎片规则。单传 --db 路径沿用旧宽表语义，指定基础库路径时同时传 --leo。

### 来源专属编目字段

v0.1.238 的字段清单包含 248 项映射和 129 个语义字段。新增的 17 项按站点保留，路径和单位见[四站编目合并目标](CATALOGUE-FINAL.md)。例如，按编号查询时可使用 `?fields=space_track_object_number,keeptrack_mass_raw,discos_active` 查看来源编号、质量原文和活动标志。编号按文本解释，质量单位未经确认，活动标志 0 表示来源明确给出否。旧快照缺列时以未知处理，须在对应站点刷新成功后核对字段覆盖。

### 平均根数证据

`spacesafety catalogue-object 25544`、MCP `catalogue_object` 与授权的 `/api/v1/catalogue/25544/evidence?fields=gp_elements` 返回 gp_elements。它独立于编目语义字段、轨道摘要和 CelesTrak 参考数据。按其他字段投影时不返回根数。操作员证据页显示可核验来源、历元、倾角及采用状态。保持原来源访问边界，不可向无权限的接收方转发。

每个站点的 state 说明可用性，elements 为完整的 `spacesafety_gp::MeanElements` 或 null。Space-Track 核对 SATCAT 国际编号和同编号 GP 配对历元。Spacebook 核对 OMM 与站内编目国际编号。两者都必须符合联合编目选定身份，排除隔离来源，检查整组数值、类型 0 和 SGP4 初始化。不会读取 TLE 文本。缺少匹配编号时不会从另一站借用身份。

`MeanElements::compare_epoch` 检查目标和参数后比较 UTC 时间，保留纳秒。目录按最新完整一组选择，同历元数值全部相同时选 Space-Track，存在任何差异时保留两份并将 selected_provider 置空。已报告再入的对象同样不选择。调用方检查 reason、selected_provider 和历元适用性，取对应站点的 elements 可原样交给 propagate_gp。不能由此推定当前精度、协方差或碰撞概率。

`spacesafety catalogue-elements` 按联合对象汇总 all、leo 和 satcat_present。reasons 按目标互斥，各站状态另计。没有 SATCAT 时不根据空的 leo 结果推断实际在轨规模。查询与统计都不改变既有传播或筛查输入。

### 同历元根数分歧

`spacesafety_gp::MeanElements::differing_parameters` 比较同一对象、同一 UTC 历元的原始数值，返回不同的结构体字段名。`separation_m(other, offset_ms)` 对两组参数按相同时间偏移分别进行 SGP4 传播，返回 TEME 坐标中的位置差模长，单位米。不同编号、不同历元、超出支持时段或传播失败时返回错误。

`gp_elements.reason` 为 same_epoch_conflict 时，conflict.fields 列出不同参数。conflict.relation 标识公开参考表或包含碎片组的视图。只查本地已有的 CelesTrak GP，核查 NORAD、国际编号、公开 SATCAT 地球在轨状态、公开分类、历元和元素有效性。reference 可能为 matches_track、matches_book、matches_neither、different_epoch、no_match 或缺表、身份和数据异常原因。对照精确到解析后数值和 UTC 纳秒，不假定不同发布者有独立观测。选取仍为空。

`catalogue-elements` 的 conflict_reference 按目标互斥，conflict_fields 按参数计数，一个目标可涉及多项。仅显式追加 --separation 时统计同历元冲突组共同历元 epoch 和 plus_24h 的位置差，分别给出 samples、failed、max_m 和 rms_m。无有效样本时最大值和均方根为空。报告不表示目标间距离、实测位置误差或碰撞风险。

## 用轨迹核对空缺的 NORAD 编号

用 SPACE_SAFETY_DB 指向同时含业务表和 Space-Track SATCAT 的现有数据库。先执行 `spacesafety norad-backfill --dry-run`。默认只读。查看 items 中的轨迹 ID、候选、快照时间、倾角与高度差和排除原因。确认后执行 `spacesafety norad-backfill --apply`，命令会按执行时的同一数据库快照重新计算并整批提交。resolved 是通过核对的数量，updated 是实际更新数。数据库错误导致整批回滚。兼容入口 norad:backfill 同样默认预览。

只核对 alive=1 且编号为空的对象。按上传时间取最新轨迹，时间不明、并列、归属不符、仅光学或无法解码时不退回旧文件。历史 OCM 只读。名称按 ASCII 忽略大小写完整匹配 sat_name。使用首点倾角和所有采样点的平均地心半径减 6378.137 km。目录平均高度取远近地点高度均值。偏差不得超过 1° 和 15 km。缺少要素或已有衰减日期的记录排除。多个候选通过、编号已占用、同批重复和 ITC 来源冲突均留待复核。

本阶段采用两次日刷新周期（48 小时）作为目录最大年龄，拒绝未来快照。轨迹不能已结束或在 21 天以后才开始。这些是本地补全限制，不代表上游保证或轨道预报精度。

纯 Rust 见 examples/norad.rs。MCP 工具 check_norad_candidates 接受 object_name、按 UTC 毫秒递增的 2 至 2048 个 EME2000 状态 states 和 1 至 50 个 candidates。每条候选含 name、norad_id、decayed、inclination_deg、apogee_km、perigee_km。仅按调用方给出的状态与候选检查轨道和名称，不检查数据库占用、时间和所有权。无唯一匹配时 norad_id 为 null。

## 修复已拆分的轨迹库

维护命令 norad-backfill 和 migrate-trajectories 依次读取进程、.env.local 的 SPACE_SAFETY_DB，默认使用已有 data/spacesafety.sqlite。不使用公开库路径，不自动建库。兼容入口 migrate:trajectories 已切换 Rust，原无参数写入改为默认预览。

```text
spacesafety migrate-trajectories --dry-run
spacesafety migrate-trajectories --dry-run --deduplicate
```

- flags 列出轨迹 ID 和完整协方差覆盖标记。每个采样点都须有可用的位置协方差。此标记不能单独证明可以计算碰撞概率。pairs 为同一对象最新 OCM 与 ITC 的关联，来源和上传类型须相同，时间区间须重叠。已有冲突或最新时间并列时跳过。检查 skipped 了解原因。
- --deduplicate 另行计算 merge_into 和 remove。只有同一运营商、名称、正编号、机动性与半径一致的活跃对象才可合并。冲突目录及受事件、交会和任务引用保护的对象保留。轨迹以对象、格式、来源、上传类型、阈值和原文摘要判重，受引用保护或筛查过的重复轨迹保留。历史 OCM 永不删除，原文始终只读。
- 预览后如明确需要执行，将 --dry-run 改为 --apply。命令重新计算计划，在同一事务内执行。加 --deduplicate 会删除符合条件的冗余对象与重复轨迹及其非 OCM 原文。已派发的筛查任务阻止写入。仍有内联 file_text 的旧库拒绝操作，禁止整库搬移。支持已拆分的库，轨迹按现有读取器限制逐条解析。

## 业务目录分块筛查

```text
cargo run --release --locked --manifest-path app/Cargo.toml --features worker -- screen-catalog --dry-run --chunk 4 --threads 2 --limit 200
```

兼容入口 screen:catalog 调用同一命令。默认只读，业务库路径与上述维护命令相同。目录按对象名称和 ID 排序，每个对象取一条记录，优先运营商星历，其次光学轨迹。仅用可复核的采样轨迹，未传播的 GP 不参与计算。身份冲突、重复 NORAD 编号、缺少文件和限制范围以外的对象计入 excluded。--limit 限定可用目标数。--chunk 是单块上限，默认 4，超过 8 按 8 处理。--threads 默认为 1，最多 8。--timeout-ms 默认 120000，最大 3600000。单次累计超过 4096 个交会结果时整批失败。

- pairs 是可用目标的无序对数。screened 仅统计有正时长重叠的目标对。no_overlap 单列。common_window 为所有可用轨迹共同覆盖的 UTC 毫秒区间，无共同窗口时为 null。计算按每一对自身的重叠区间执行。coverage 只描述本次目录覆盖，full 不能外推到全部在轨卫星。空事件列表不代表安全。
- events 中 tca_epoch_ms 为 UTC 毫秒，total_miss_distance_km 为三维距离，miss_distance_km 优先采用交会平面投影，rtn_km 沿用主目标坐标系。半径来自对象记录。借用协方差或半径缺失时不输出可用 Pc，核对 pc_failure_reason 和 low_relative_speed。
- time_coverage 按启动时刻 as_of_ms 统计覆盖当前时刻、已过期和未开始的目标数。历史弧段也可回放，当前覆盖数为零时不能作为实时监测结果。
- 经授权写入时，将 --dry-run 替换为 --apply 加本次预览的 confirmation，保持相同输入和目标范围。计算重新读取同一批输入，输入变更或队列被占用则拒绝写入。命中的事件、CDM 和 ss_catalog_screen 回执一并提交。相同目标对和输入重复执行不重复发报。命令不改变筛查任务和候选晋级状态。仅对明确需要发布的业务时间段应用，不应把历史回放当成当前风险。

### 时间窗索引

MCP `screen` 可传入整数 window_ms（0 至 4,294,967,295 毫秒），返回 prefilter.window_ms、primary_windows、secondary_windows 和 excluded。零关闭联合预筛，独立的 radial 诊断仍保留。省略时不构建时间窗。完整事件与最近距离始终计算。

调用 `spacesafety::windows::WindowIndex::new(&samples, window_ms)?` 为每条 EME2000 轨迹建立只读索引。window_count() 返回非空窗口数。a.excludes(&b) 为真才可排除，不能据此判断最近距离或碰撞概率。需要最近距离时直接调用 closest。采样或坐标更改后重建索引。负窗口无效，零窗口仍校验输入。

每段按起点所属的 UTC 窗口分组，包含两个端点并记录实际时间跨度。窗口短于采样间隔时仍覆盖整段，无须假设卫星速度。两个窗口同时结束时同步推进，避免调换主次目标改变排除结果。检查命令为 `cargo test --locked --release --lib windows::`。

### 地心距预筛

在同一地心坐标系中对每条轨迹调用 `spacesafety::radial::RadialEnvelope::from_samples`。min_km 和 max_km 是地心距，单位 km。轨迹改变后必须重算。仅当 a.excludes(b) 为真时才能据此排除该对。其余仍须检查时间交集并调用 screen。示例见 `cargo run --locked --example radial`。

对分段线性位置模型，线段上地心距的最大值在端点，最小值还需检查地心到线段的垂足。两地心距之差不会超过两点间距。仅在区间间隔大于 RTN 筛查框半对角线加 1 mm 时排除。这个结论不直接适用于另一种插值或传播模型。筛查和探针设置非零 --window 时启用两种预筛，pruned 是二者合计且不重复计数，--window 0 同时关闭两者。

MCP `screen` 始终执行完整双目标计算。附带的 radial.primary_km 和 radial.secondary_km 各含 min、max，单位为 km，表示包含线段内部极值的地心半径范围。radial.excluded 为 true 时，两条输入轨迹在当前线性插值模型下的径向间隔足以排除进入筛查框的可能。false 只表示需要进一步计算。

### 只读筛查测量

screen-catalog 和 screen-parallel 的 block_track_loads 与探针的 loads 都统计分块阶段实际加载的轨迹条数，含重读，不含初次选择。每行先处理本块，再按块号降序处理后续块，最后处理的相邻块直接作为下一行首块。复用范围限于同一事务中的一次分片计算。输出按原始目标对排序。

```text
spacesafety probe-screen 300 --block 8 --window 120000 --shuffle
```

默认取前 300 条合格轨迹，上限 1024，下限 2。单线程，以固定种子改变遍历顺序，保留主次方向。--window 0 关闭窗口预筛。--timeout-ms 默认 120000。只读，不输出原文、凭据、CDM 或写入确认码。

selection_ms 包含首轮读取、解析、坐标转换与指纹计算。load_ms 包含分块重读与核验，loads、loaded_states 和 loaded_covariance_states 包含重读次数。Rust 直接构造状态和协方差，无单独打包阶段。window_build_ms 单列。pair_timing 包括重叠检查、预筛和实际进入精算的逐对耗时，分段下界包含、上界排除，末段上界为空。overlap_segments_screened 和 overlap_segments_pruned 按时间交集内双方采样点的并集分段计数，统计开销只进入 elapsed_ms。event_count 是事件数量。用相同 snapshot 对照不同配置，记录 debug_assertions，禁止从小样本推断整星座性能。

### 并行预筛与分片恢复

```text
spacesafety screen-parallel --dry-run --threads 4 --block 8 --window 120000
spacesafety screen-sharded --dry-run --size 1000 --from 0 --to 3 --resume
```

使用 worker 特性构建。兼容入口 screen:parallel 和 screen:sharded 直接调用 Rust。两条命令默认只读，线程数按可用并行度选择，最多 8。--block 和 --chunk 均为内存块大小上限，同时指定取较小值且不超过 8。--size 控制每个分片负责的主目标数，与内存块大小独立。

- --window 单位为毫秒。并行和分片默认 120000，screen-catalog 默认 0。设置为 0 可关闭预筛做对照。用每段起点所在的绝对时间格分组，两端位置均纳入边界，避免遗漏跨窗相交。仅在所有重叠区间都确定超过筛查框半对角线时排除。pruned 已计入 screened。预筛只适用于当前线性插值算法。
- 分片从 0 开始，--from 包含起始片，--to 不包含结束片，范围相对完整排序固定。每片主目标只与其后方目标配对。pairs 为此次范围覆盖的数量，possible_pairs 为全部可用目标的组合数。events 为结果数，cdms_written 是本次实际新增数。需要逐条查看时用 screen-catalog 或 screen-parallel。
- --resume 只跳过已提交并复核的分片。resumed_pairs 和 resumed_shards 统计复用数，newly_pruned 仅统计此次计算的预筛排除数。检查 time_coverage、coverage 和 excluded 再解释结果。分片命令的 confirmation 绑定目标输入、版本、分片大小及本次范围。写入前需核对预览并取得授权，再用相同范围和 --apply 加该确认值执行。
- 每片分别在业务库的同一事务保存 CDM、回执与 ss_catalog_shard 进度，不保存轨迹正文。单片超过 4096 个交会结果或命令超时，已完成片仍保留；调整超时或缩小分片并重新预览。程序中断后用原范围和 --resume 复核再继续。变更输入后不能用旧确认值，损坏的检查点与缺失的 CDM 会报错。旧 data/sweep-state.json 不含轨迹摘要，因此不读取或覆盖它。
