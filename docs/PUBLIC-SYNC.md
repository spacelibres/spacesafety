# SpaceSafety 多源同步计划与验收

### 参考数据与轨道格式核验

显式指定 SPACE_SAFETY_DB 后运行 `spacesafety data-schedule --reference --status` 只读查看计划。换成 `--once` 仅请求到期接口，`--loop` 持续运行。Windows 追加 `--windows-vault` 可读取系统中已有的 Space-Track 配置。无 Space-Track 配置时只核验 Spacebook 公共接口。此任务独立于轨道传播和交会通报调度。

任务包含 Space-Track DECAY、BOXSCORE、LAUNCH_SITE 和 Spacebook 普通 TLE、XP-TLE、OMM KVN、OMM XML。Spacebook 核验流式读取完整响应，使用现有体积限制、格式检查、频率和请求互斥。内存中按编号去重比对，不生成归档文件，不覆盖 JSON 根数。与原归档流程共用请求间隔，需留原文供离线处理的部署应协调两者时间。

参考调度另含 Spacebook EOP 和 SpaceWeather，共九个接口。两路环境响应在内存中校验，使用现有观测导入规则。reference_environment 按来源保留最新发布时间和摘要，仅 EOP 额外保留显示片段。该任务不写原文归档或归档检查点。

本地验证时将 SS_TEST_EOP、SS_TEST_WEATHER 分别指向仍在有效期内的两份 KVN 文件，执行 `cargo test --manifest-path app/Cargo.toml --features http local_environment_pair -- --ignored --nocapture`。测试仅写内存数据库。

检查 source_fetches 的状态、记录数与空路径，并对照 orbit_reference 的最新汇总。未取得完整 JSON 基准时没有重合数。不同格式的抓取时刻可能不同。

### Space-Track 轨道更新与存储

继续按原周期核验全量 GP，保留完整性检查和原子提交。GP 按历元、名称和两行 TLE 比较，OMM 按历元和全部传播字段比较。同历元也允许更正。仅 OMM 变化时不改 GP 时间。判断来源新鲜度使用 source_fetches 的成功确认，不能取 GP 行 updated_at 代替。

storage_full 表示 SQLite 报告容量上限，可能来自卷、临时库或数据库页数限制。storage_failed 表示其他 SQLite 错误。snapshot_rejected 只表示快照未应用。空间耗尽时失败记录本身也可能无法提交，缺少记录不能证明成功。

### 仅交会通报与再入预报

`spacesafety data-schedule --alerts --status` 只读预览 CDM 和 TIP。Windows 可追加 `--windows-vault` 读取本机凭据，不提示输入。显式指定数据库后，用 `--once` 检查一次到期源或 `--loop` 按台账运行。CDM 至少间隔 60 分钟，TIP 至少间隔 360 分钟。与完整调度共享禁用、重试及互斥记录，避免同时部署重复任务。仅传输结构化通报，不触发 GP、OCM、编目或环境下载。缺少凭据时会报告 credentials_missing。

1. 以项目接口注册表、下载配置与实际环境为准，逐项核对鉴权和连接结果。公开接口优先。没有凭据时跳过该提供方，不猜测凭据，不以历史盘点数字替代实测。
2. 轻量同步只保留当前 SATCAT、活动目标 GP、Starlink 清单、SOCRATES 快照和观测快照。禁止抓取或保存 OCM。ITC 沿用本地样本预算。按 NORAD 编号关联，区分编目记录、预报和观测。
3. 按源独立校验表头、记录数、完整性与时间。原子替换，失败继续保留上一次成功数据。不同来源的编号重合不能重复计数。保留上次成功时间、行数和失败原因。GP 请求间隔至少两小时。
4. 验收使用非星链在轨目标、历史再入记录、本地 ITC 和无结果搜索。检查分页、单一编号、时间线与观测。对照 SQLite 实测数量和磁盘增量，确认无新增 OCM，并分别报告成功、暂不可用、未配置的来源。

## v0.1.169 Spacebook 轨道补充

[COMSPOC Spacebook](https://comspoc.com/spacebook) 的公开 [SATCAT](https://www.spacebook.com/api/entity/satcat) 与 [OMM JSON](https://www.spacebook.com/api/entity/omm/json) 供本地核对和推算。命令不读取 Spacebook 账号。先用 `spacesafety sync-spacebook --status` 检查到期时间，使用 `spacesafety sync-spacebook --once` 在已有数据库中更新。未加入常驻轮询。若网络需要代理，请使用部署环境已配置的 HTTPS_PROXY。请求禁止重定向。

|来源|最短间隔|字节上限|最低记录数|保留字段|
|---|---|---|---|---|
|SATCAT|24 小时|32 MiB|60000|NORAD、国际编号和再入日期|
|OMM|4 小时|48 MiB|28000|NORAD、国际编号、UTC 历元与 SGP4 所需数值|

两组分别在完整解析后提交。比上次减少超过 10%、重复编号、无法解析、最大历元回退均保留旧表。缺少国际编号的 SATCAT 记录不用于匹配。常规同步不保留下载原文、TLE、OCM 或历史快照。需要保留公开 SATCAT 或 OMM JSON 用于离线回放，或采集 KVN、XML 用于独立核对时，使用[显式单次归档](RUST-API.md#spacebook-单次下载与离线回放)，仍禁止存储 OCM。只接受 CCSDS OMM 3.0、地心 TEME、UTC、公开分类、SGP4 和星历类型 0。不能把 XP 模型直接交给普通 SGP4。

先同步 CelesTrak SATCAT、GP 和碎片组。Spacebook 只填补公开 GP 中完全没有的编号，要求两套编目与 OMM 的国际编号完全相同，双方均无再入日期。原有 GP 过期仍显示超窗。地球和 `spacesafety leo-coverage` 以相同的实测 EOP 参考时刻推算，按实际成功数量标注来源。分母仍为 CelesTrak 低轨编目。该补充不改变匿名 TLE、编目导出、跨源比对和交会筛查输入。

## 六路公开数据监控

`data-schedule --monitor --status` 只读预览无线电、太阳活动、发射清单、SOCRATES、空间天气和地球定向。使用 --once 或 --loop 时显式指定数据库。沿用每路请求记录，与编目、轨道、通报和参考调度隔离，不需要凭据。

## v0.1.302 定时更新低轨碎片

显式设置 SPACE_SAFETY_DB 并确认 SATCAT 有碎片记录。先执行 `spacesafety sync-debris --status`，确认无待核查错误后运行 `spacesafety sync-debris --loop`。各组按最早到期时刻唤醒，每组间隔至少 120 分钟。未到期的任务不发请求。需要更长间隔时沿用 data_sources 中的 refresh_minutes。该进程独立于 data-schedule，休眠时释放数据库连接。

当任一启用分组的 last_error 非空，定时模式停止，状态报告标记 review_required。核查网络、上游错误或存储状态，待冷却结束后使用 `sync-debris --only GROUP` 手动验证故障分组，成功后重新启动循环。遵循 [CelesTrak 使用规则](https://celestrak.org/usage-policy.php)，请求不发送条件头，非 200 响应按失败处理，内容相同的成功响应由摘要去重。

## v0.1.167 公开低轨碎片

先同步 SATCAT。用 `spacesafety sync-debris --status` 只读检查，再用 `spacesafety sync-debris --once` 按顺序刷新到期分组。也可用 `--only` 指定 `fengyun-1c-debris`、`iridium-33-debris` 或 `cosmos-2251-debris`。默认不加入后台轮询。遵循 [CelesTrak 目录](https://celestrak.org/NORAD/elements/) 和[使用限制](https://celestrak.org/usage-policy.php)，每组至少间隔两小时，失败后暂停本轮并排查原因。

各组独立提交。ct_all_gp 优先保留 ct_gp，仅补充 SATCAT 中同号、国际编号一致且类型为 DEB 的记录。未同步的库沿用 ct_gp。执行 `spacesafety leo-coverage` 时核对参考时刻、缺根数及超窗数。三组数据只覆盖部分碎片，无法代表整体碰撞风险。授权源和 OCM 均不进入此视图。

## v0.1.165 跨源覆盖与一致率

核对联合编目请执行 `spacesafety catalogue-compare --union`，只看 LEO 追加 `--leo`。全量包含历史目标，LEO 取联合编目与公开 SATCAT 在轨低轨判定的交集。每个站点每个目标每个字段只取一个合格原生值，同站多表不重复计数。跨站补入、扩展、被隔离或暂缓选取的字段不参与互证。先查看 tables 判断是否有数据，再查看 fields 下各字段的 pairs。两站可能共享上游，一致率只描述当前字段值，不代表测量精度或轨道同历元。

表级诊断在本地基础库执行 `spacesafety catalogue-compare --leo`。这个命令只读已有表，既不联网也不持久化明细。使用单个读事务，按 NORAD 排序逐组比较。输出仅含汇总数据，但可能涉及授权来源，限有权限的工作区使用。需要了解时效时同时查看 `data-health --json`。

|字段|解读|
|---|---|
|universe|十张表中出现过的正整数 NORAD 编号并集。无表时命令失败。|
|selected|--leo 只计入符合公开 SATCAT 低轨判据、无 Space-Track 衰减记录且该来源无歧义的编号。没有 ct_satcat 表会报错。|
|sources|各表的唯一编号数、同号多行的编号数及唯一编号占并集的比例。未配置的表为 null。|
|fields.*.coverage|在选中范围内分列有效、无效、缺失、同号歧义和模型占位。来源不支持的字段省略。fraction 为有效数除以 selected。|
|highest_coverage|有效覆盖最高的来源列表，保留并列。没有有效值时为空。不会写入用户偏好。|
|pairs|common 为两边可比较的编号数，same 为容差内一致数，fraction 为两者之比。分母为零时为 null。共同样本至少 100 且一致率严格低于 95% 才标记 review。|

不带 --leo 时采用旧 catalogue:compare 的宽松范围，按 Space-Track、旧 satcat、公开 SATCAT、DISCOS 顺序取首个无歧义的来源。日期可解析时排除该编号，否则保留，无这些来源的编号也保留。DISCOS 给出的是预测日期，这个模式不能证明目标仍在轨。新增两套 GP 和 Starlink 清单只贡献可直接比较的字段。公开 GP 仅比较名称、国际编号和倾角，Space-Track GP 以及清单仅比较名称。

26 个字段的规则沿用旧脚本的比较容差。倾角绝对差不超过 0.5 度，周期不超过 0.5 分钟，近远地点不超过 20 km。质量、干重与硬体半径允许 1% 相对差，截面积、长度、翼展、直径与弹道系数允许 5%，分母取较大值。排除质量 5 kg 且平均硬体半径 5 m 的旧物理模型占位行。允许零度倾角和零近地点。文本统一大小写、分隔符并保留非拉丁文字，目标类型展开 PAY、DEB、R/B。日期按 ISO 或 GCAT 英文月份取有效日历日。无效值不进入一致率分母。

一致率反映两张快照在给定容差下的差异。不同历元、命名规则、预测再入日和已确认再入日、发射质量和在轨质量等都可能造成差异。不得据此推断精度、自动改写来源或作出规避决定。

## v0.1.163 多源分类

`spacesafety catalogue-classify` 对当前基础库执行只读统计，使用与 data-health 相同的路径设置。输出含全部历史编号的轨道分组、判定依据、目标类型、前十个国家与地区代码、前十二个名称家族和任务用途。读取本地已有数据，不请求供应方。授权数据应在受控环境内使用。

- `rows` 按正 NORAD 编号去重。覆盖 CelesTrak SATCAT 与 GP、Starlink 清单、Space-Track SATCAT 与 GP、KeepTrack、DISCOS、GCAT 发射资料及旧 satcat 中的 Analyst Sat。KeepTrack 或 DISCOS 同号多行时跳过该来源的歧义记录。不会把来源行数相加。
- `regimes.LEO` 包括历史数据。优先取地球中心 CelesTrak 高度对，再取 Space-Track 或 Analyst Sat 的完整高度对。远地点必须低于 2000 km，近地点非负且不超过远地点，远地点为零无效。没有有效高度时可采用 GCAT 声明，GTO 归入 HEO。明确非地球中心的记录保持未知。GEO 沿用高近地点分组，不能单独证明同步。
- `in_orbit_leo` 和 `in_orbit_leo_classes` 仅统计 CelesTrak 标为 EA 和 ORB、有合格低轨高度、且 CelesTrak 与 Space-Track 均无衰减日期的目标。载荷、火箭体、碎片和未知分开计数。此数无法证明目标仍正常工作，也不能作为碰撞概率。
- 细类优先采用 DISCOS，再看 Space-Track 与 CelesTrak。星座与运营方按名称规则关联，可能含碎片。用途只取 KeepTrack。缺失的统计项不一定表示实际数量为零。

需要兼容旧宽表时，先核对预览与输入来源，再运行 `spacesafety catalogue-classify --apply`。该命令以单事务重建 object_classification，拒绝空输入和丢失原有编号的替换。相同编号的字段会按当前来源重算，缺失来源可能使旧字段变为未知。已有表须包含当前完整列。匿名统计直接读取公开表，证书工作区的实时统计可使用 DISCOS 细类和 KeepTrack 用途。

## v0.1.162 观测调度与传输超时

运行 `data-schedule --loop` 时，公开射电和太阳观测共用独立线程，其他来源按原顺序执行。每个线程按各自来源的最早可请求时间唤醒，分别输出一份 JSON，按 sources 中的 id 识别来源。兼容入口 `sync-public --watch` 也分别输出两组结果，每组完成后等待五分钟。选一种常驻方式即可。单次执行与预览仍返回合并结果。

SOCRATES 每次请求最多 900 秒，连接、等待响应头、单次读取分别限制 90 秒。继续限制传输和解码体积各 64 MiB，失败不重试、不覆盖已确认数据。其他公开大文件仍为 360 秒，观测为 20 秒。

1. 用 `data-health --json` 查看 public-socrates 的 lastConfirmed 和 failureReason。timeout_global 表示总时限到期，timeout_read 表示单次读取超时，未归类时为 null。原始错误正文不进入健康报告。
2. 用 `data-schedule --status` 只读检查 next_allowed_utc。距上次请求至少八小时。确认配置指向同一数据库，避免误用其他数据库的额度。
3. `sync-socrates --db <路径>` 会在到期时发起请求。失败或冷却期间返回非零退出码，retained 为 true 时 snapshot 仅描述旧数据，不写归档。确认恢复需看到 ok 或 unchanged 以及 lastConfirmed 前移。未确认前不得把旧交会预报当作最新情况。

## v0.1.160 Space-Track 再入、统计与发射场

沿用下文同一账号和预算。配置后 `data-schedule --status` 预览七个 Space-Track 源。只有 `--once` 和 `--loop` 才会请求到期源，登录失败或两次未授权后同一调度进程冷却十分钟。不会在本机归档响应。

|调度标识|最短周期|传输和解压各自上限|发布规则|
|---|---:|---:|---|
|space-track-tip|6 小时|16 MiB|按编号、消息时间、预计再入时间保留预报|
|space-track-decay|24 小时|80 MiB|按编号、消息时间保留修订，同键优先 Historical|
|space-track-boxscore|24 小时|2 MiB|整表替换，至少 50 行|
|space-track-launch-site|24 小时|2 MiB|整表替换，至少 20 行|

统计和发射场初始门槛按项目历史样本设置。比上次减少超过一成时保留旧表。历史消息允许非空增量。TIP 的 WINDOW 按分钟读取，缺失保留 NULL，不能当成零误差。经度接受 −180 至 360 度，大于 180 度时减去 360 度。时间按 UTC 解析。预报记录不会自动标记目标已再入。用 `data-inventory --domain tip --json` 和 `data-inventory --domain decay --json` 核对历史，以 `data-health --json` 查看同步状态和配额。

## v0.1.159 Space-Track 根数与编目

沿用下文凭据和共享预算。预览增加 space-track-gp（120 分钟）与 space-track-satcat（1440 分钟）。每个到期源发一次批量查询，鉴权过期时沿用一次重登重试。3LE 传输与解压各限 16 MiB，SATCAT 各限 80 MiB。按行或按对象暂存至 SQLite 临时表，响应完整后才申请主库写锁。未存储整份响应。

本机初始门槛沿用公共快照下限，GP 8000 条、编目 60000 条。重复编号、丢失超过上次一成或最新根数历元倒退均不发布。仍在本次 GP 列表中的同一目标保留较新历元。SATCAT 原子替换，保留衰减和发射字段。两个源分别记账，未写入运营方轨迹或公共索引。单目标接口选择规则见 [Rust API](RUST-API.md)。

## v0.1.158 Space-Track 公开交会消息

设置 SPACE_SAFETY_SPACETRACK_USER 和 SPACE_SAFETY_SPACETRACK_PASS 后，`data-schedule --status` 会列出 space-track-cdm-public。仅预览计划，不登录或扣额。显式设置 SPACE_SAFETY_DB 后可用 `data-schedule --once` 刷新所有到期源，或用 `--loop` 复用内存会话。刷新最短间隔一小时，失败后等一小时。不要同时运行同一源的旧下载任务。

新旧程序需在相同工作目录启动，或统一设置绝对目录 SPACE_SAFETY_ST_BUDGET_DIR。默认 data/space-track-budget.sqlite，兼容旧 JSON 初值。每次登录和查询前分别扣额，默认 UTC 每小时 60 次、每天 1500 次，沿用 SPACE_SAFETY_ST_HOURLY_LIMIT 与 SPACE_SAFETY_ST_DAILY_LIMIT。数据库不可用即停止请求。HTTP 429 和正文限流提示封锁本小时。401/403 最多重新登录一次。通过 `data-health --json` 检查实际用量。

只接收完整非空数组，传输与解压各限 8 MiB，最多 50000 条。按 CDM_ID 原子更新公开消息表，未出现的历史记录保留。无本地响应文件、会话文件或 OCM。公开交会消息不参与自算 Pc 的输入。

## v0.1.157 ESA DISCOS 分页同步

在本机环境或未提交的 `.env.local` 中配置 `SPACE_SAFETY_DISCOS_TOKEN`，并指定已有基础库。选库顺序与统一调度相同。令牌只进入固定 ESA 主机的请求头。未配置时，单独调用返回 1，统一调度跳过这六组。按凭据组合，预览显示 8 项公开任务、14 项单一授权源与公开任务，或 20 项全部可选任务。

```bash
cargo run --manifest-path app/Cargo.toml --locked --release -- data-schedule --status
# Windows 可显式读取已保存的 DISCOS 凭据，仅在当前进程使用，不写凭据、不读取其他站点。
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-discos --windows-vault --only fragmentations
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-discos --only fragmentations --max-pages 2
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-discos --only objects
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-discos
```

| --only | 请求的资源 | 消费表 |
|---|---|---|
| objects | objects | discos_objects |
| fragmentations | fragmentations | discos_fragmentation |
| launches | launches | discos_resource |
| launch-vehicles | launch-vehicles | discos_resource |
| reference | object-classes、launch-sites、tags、fragmentation-event-types、constellations/families、launch-vehicles/families、inhabitable-spacecraft | discos_resource |
| orbits | destination-orbits、initial-orbits | discos_resource |

每组至少间隔 1440 分钟。--only 也接受带 discos- 前缀的项目 ID。--max-pages 为本轮每组的页数上限，默认读取至该组结束。统一调度 --loop 每轮每组最多推进 1 页，--once 对到期组运行至结束或故障。无分页总数时按页号继续至空页，不跟随返回的链接。返回 partial 仅表示进度，确认入库请检查 ok、processed 和 data-health。received 包括无 NORAD 的 DISCOS 记录，processed 为正式表写入数。

物体表用 satno 关联 NORAD，跳过无可用编号的对象。质量为 kg，尺寸为 m，截面积为 m²，非正值留空。碎裂日期沿用来源精度，坐标为度，高度为 km。其余资源按来源、资源路径与 DISCOS ID 区分，保留属性及关联编号。历史轨道只用于追溯，不能作为当前轨道预报。

单次请求 60 秒，传输与解压后各限 4 MiB，每组解压后合计不超过 256 MiB。阶段表 discos_stage 和断点 discos_work 只供恢复使用。完整组提交后清除。租约 120 秒，每页续期。连接中断、限流等可在下次到期时续传，超过 24 小时的断点在下次领取时重建。重复 ID、分页矛盾、无效响应、空组、写入量不足上次 90% 等会拒绝整组并清理本次暂存。90% 是本地保护阈值。分组摘要按资源路径、页号和响应字节依次计算，不能直接与旧归档文件摘要对比。

普通失败至少等待一分钟。401 或 403 暂停同库所有 DISCOS 请求一小时，429 读取 Retry-After，最少等待一分钟，缺失时等待五分钟。24 小时间隔是成功后的检查周期。调度期间请勿同时对同一数据库运行旧版 DISCOS 归档下载与导入，避免旧归档回放覆盖新快照。旧版多源脚本仍服务于其他源及历史回放。

## v0.1.156 KeepTrack 物体编目

配置 `SPACE_SAFETY_KEEPTRACK_KEY` 后，统一调度增加物体编目和下节的五类数据。单独执行以下命令时，除读取本地样本外均需密钥。

```bash
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-keeptrack
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-keeptrack --dry-run
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-keeptrack --dry-run --input sample.json
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-keeptrack --norad 25544
```

- 默认读取 /v4/sats，遵守 24 小时最短间隔、15 分钟租约和 1 小时失败退避。选库与下节相同，可用 --db 指定。已有编目和上次成功时间在同一事务中更新。单次请求限 180 秒，传输和展开后各限 64 MiB。按对象解析，临时表使用 SQLite 文件缓存，不保存原始响应。解析结束或中途失败均清理临时表。
- --dry-run 发起真实请求并统计覆盖率，不写目标库或刷新台账。附带 --input 时只读本地原始 JSON 数组，不请求网络。该选项不可用于替换真实编目。--norad 只查询一个正整数编号对应的 /v4/sat/{id}，不自动批量重试，不修改全表。
- 默认不另存 TLE 或 JSON。显式 --archive-dir DIR 才在成功替换时按 UTC 日期导出已映射字段和 TLE。旧 npm run keeptrack:sync 默认保留 data/archive/keeptrack-sats 下的空日期目录，供旧日调度识别本日已检查。未到期时只表示跳过，实际更新时间以数据库为准。直接使用 Rust 命令不生成标记。
- 来源保留在 keeptrack_object 的 source 和 source_urls。与旧入口一致，使用 TLE 第一行的数字编号，其余有国际编号的记录按临时目标处理，norad_id 为 0。此规则仅用于 KeepTrack，不能据此识别其他来源的 Alpha-5 编号。无可用标识的行单列。相同键取最后一行，正式编号对应不同 COSPAR 时拒绝整批。零或负数质量、尺寸和雷达截面积保留为缺失。宽表仅取正式编号。
- 统计包含原始行数、缺失标识、重复、正式和临时目标数及去重后的字段覆盖率。首次发布要求至少 10000 个不同正式编号，已有快照还要求正式编号数量达到前次的 90%。这是本机防误覆盖规则，不能证明生产数据完整。旧版仅以 NORAD 为主键的表在成功替换时升级。

离线复测可运行 `cargo test --manifest-path app/Cargo.toml --locked --release --test keeptrack_catalogue -- --ignored --nocapture`，输入为 50539 个模拟目标。测试结束后清理样本。

## KeepTrack 事件持续更新

Windows 可使用 `spacesafety sync-keeptrack-feeds --windows-vault --watch`。启动时优先用现有配置，缺少密钥才读取当前用户的 SpaceSafety/catalogue/keeptrack 条目，不读其他凭据。修改后重启该进程。省略 --watch 只执行一轮。每轮结束等待 15 分钟，真实请求仍受以下每日限制和失败退避约束。守护模式不能指定 --archive-dir。单组失败保留旧快照，其他组继续检查。此任务独立于四站编目，已启用完整 data-schedule 的部署无需再开。

## v0.1.155 授权事件源与全量 SOCRATES

仅在本机环境或未提交的 `.env.local` 中设置 `SPACE_SAFETY_KEEPTRACK_KEY`。不要把密钥作为命令参数。统一调度启动时读取设置，配置后启用下表 5 组及上节物体编目。单独运行授权命令而缺少密钥时退出 1，不访问数据库或网络。

```bash
cargo run --manifest-path app/Cargo.toml --locked --release -- data-schedule --status
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-keeptrack-feeds --only reentries
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-keeptrack-feeds
cargo run --manifest-path app/Cargo.toml --locked --release -- sync-socrates
```

| --only | KeepTrack v4 路径 | 当前快照 |
|---|---|---|
| conjunctions | socrates/latest | keeptrack_conjunction，供应方交会摘要 |
| reentries | reentries | keeptrack_reentry，再入时间窗为小时 |
| launches | launch-history 下的 years、by-vehicle、by-site、months | keeptrack_launch_stat |
| upcoming | launches | keeptrack_upcoming_launch |
| metrics | metrics 下的 active、inactive、payload、debris 各自的 count 及 health | keeptrack_metrics |

每组默认 24 小时，配置只能延长。单次 HTTP 超时 120 秒，传输和解压后各限 8 MiB，不跟随重定向。15 分钟租约过期后允许接管，失去租约的请求不能提交。失败后从上次尝试计时退避 1 小时。空数组、缺少必需字段、重复主键或多请求组任一请求失败时，保留该组旧数据并报告失败。若供应方确实暂无预报，也会保留旧快照，须检查其时间和抓取状态。成功表示已处理响应，不代表内容一定有变动。

`sync-socrates` 复用公开 SOCRATES 的 8 小时请求限制，查询全量表 `socrates_event`，返回条数、有效最大概率数量、1 公里内事件数、最近距离和未来事件数。KeepTrack 交会摘要不会参与全量统计。两个来源的最大概率均不等同于 CDM 碰撞概率，值为 1 的占位符按缺失处理。

兼容命令 `npm run keeptrack:feeds` 和 `npm run socrates:sync` 调用相同的 Rust 实现。两条命令可传 `--db PATH`，否则按下文基础库设置选库，完全未配置时沿用旧命令的 `data/catalogue.sqlite`。需要与统一调度共享租约时应显式配置同一基础库。

默认不生成额外 JSON。显式 `--archive-dir DIR` 以 UTC 日期写入所选字段。为两条命令指定不同目录，二者均沿用旧文件名 socrates-日期.json。KeepTrack 仅在成功更新时导出，未到期时跳过。全量 SOCRATES 可导出现有快照。文件写入失败时退出 1，已提交的数据库快照仍然有效。

## v0.1.154 公开数据与环境统一调度

在仓库根目录运行。使用已有 SQLite 基础库，优先读取进程环境，再取同名的 `.env.local` 设置。选库顺序为 `SPACE_SAFETY_BASE_DB`、`SPACE_SAFETY_DATA_DIR/spacesafety-base.sqlite`、`SPACE_SAFETY_DB`。写入模式要求至少设置其中一项，库不存在时退出。只读模式还可使用诊断命令的默认库。

```bash
cargo run --manifest-path app/Cargo.toml --locked --release -- data-schedule --status
cargo run --manifest-path app/Cargo.toml --locked --release -- data-schedule --once --dry-run
cargo run --manifest-path app/Cargo.toml --locked --release -- data-schedule --once
cargo run --manifest-path app/Cargo.toml --locked --release -- data-schedule --loop
```

前两条只读预览，不建表、不发请求。后两条分别执行单轮或常驻。常驻在一轮完成后重新读取租约，按最近到期时间等待，至少间隔 5 秒。最长休眠由 `SPACE_SAFETY_SCHEDULE_INTERVAL_MINUTES` 控制，默认 10，接受 1 至 1440 的整数。每轮输出一行 JSON。按 Ctrl+C 停止。

| 来源 | 默认间隔 | 到期依据 |
|---|---|---|
| SatNOGS、NOAA GOES | 5 分钟 | observation_feed.checked_at |
| GP、Starlink 文件名清单 | 120 分钟 | public_sync.checked |
| SOCRATES | 480 分钟 | public_sync.checked |
| SATCAT | 1440 分钟 | public_sync.checked |
| 空间天气、地球定向参数 | 1440 分钟 | 与当前快照摘要相同的最近成功或未变请求的完成时间 |

公开端点采用配置与默认间隔中的较长者，失败也计时。两个环境端点遵守配置的正整数分钟间隔，失败后至少等待 15 分钟，执行租约 5 分钟。停用时无下次时间。下次允许请求的时间表示最早可尝试的时刻，实际数据新鲜度另看 `data-health`、`data-inventory`。已有旧快照但没有成功记录时，`last_success_utc` 为空。

JSON 的 `state` 是计划时的状态。只有 `due` 会进入抓取事务，抢占后 `result.status` 可以为 `not_due`、`running` 等跳过状态。未到期时不打开写连接。单轮中抓取失败、仍在退避、账本损坏或本地执行异常会使退出码为 1，其他端点继续执行。预览遇到无效账本也会返回 1。输出不含请求正文或外部报错原文。

未配置授权源时只调度上表八项。Starlink 仅取清单，不下载 OCM。旧 `npm run data:schedule` 仍涉及其他授权源、物体编目和重建。切换公开数据常驻进程前，先核对基础库与旧环境进程使用的 `SPACE_SAFETY_DB` 一致，待在途请求结束后停止两条旧 watch，再运行统一命令。回滚时停止统一进程，恢复 `sync-public --watch` 与 `sync-environment --watch`，保留原检查时间和租约。

## v0.1.101 Rust 入口

运行 `cargo run --manifest-path app/Cargo.toml --locked --release -- sync-public`。可追加 `--only gp`、`--only satcat`、`--only manifest`、`--only socrates`、`--only radio`、`--only solar` 或 `--only observations`。GP 可用 `--only gp --wait-due` 等待到期后检查一次。单独追加 `--watch` 每五分钟唤醒，按来源到期联网。停止进程后不再定时刷新。原 npm 脚本调用 Cargo，要求 Rust、SQLite 及 TLS 开发环境，见 [构建与迁移计划](RUST-LEO-PLAN.md)。

数据库优先使用 SPACE_SAFETY_BASE_DB，再检查 SPACE_SAFETY_DATA_DIR 的拆分库，然后使用 SPACE_SAFETY_DB 或 data/spacesafety.sqlite。逐项读取环境变量及 .env.local 中的路径。采集失败不覆盖有效数据。GP 与清单至少间隔两小时、SATCAT 一天、SOCRATES 八小时、两种观测五分钟。CSV 流式解压，每行最多 16 KiB。GP、SATCAT、SOCRATES 和清单分别限制 12、24、64、4 MiB，两种观测各限 4 MiB。大表使用 SQLite 临时表，不保留原始响应。

本轮实际读取 GP 16,949 条（其中 5,811 条名称不以 STARLINK 开头）、清单 11,138 条，观测窗口一次抽查为 24 条接收记录、1,437 个 X 射线样本。GP 是活动目标根数，不能视为精密实测轨迹。公开目录去重后 71,692 个目标，既有轨迹仍为 8 条。数据库 quick_check 返回 ok，主文件 71,221,248 字节。

运行 `cargo test --manifest-path app/Cargo.toml --locked --release replay_public_snapshots -- --ignored --nocapture` 需 SPACE_SAFETY_DB 指向已有完整数据库。只读导出内存测试样本，经独立临时数据库复核 SATCAT 71,692 条、GP 16,949 条、SOCRATES 171,879 条，除刷新时间外业务字段一致。该回放不能代替下次到期的供应方格式校验。本地目录按编号降序，列表第 1434 页末尾为 NORAD 1。已查验 25544、2、ONEWEB 和空结果。单库模式用 /catalogue?norad=25544，路径型详情需要宽表。

## 2026-12-21 早期实测（历史记录）

| 接口 | 结果 | 覆盖与限制 |
| --- | --- | --- |
| CelesTrak SATCAT | 71,692 个唯一 NORAD 编号 | 28,660 个载荷、6,945 个火箭体、35,969 个碎片、118 个未知类型。35,957 条带有再入日期。 |
| CelesTrak SOCRATES | 171,879 条，解析跳过 0 条 | 取代 4,495 条最近距离样本。页面按时间和相对速度过滤，数量会少于入库总数。属于外部预测。 |
| Starlink MANIFEST | 11,138 条 | 全部包含在 SATCAT 中。保留已有 8 条 ITC 轨迹，没有新增 OCM。 |
| SatNOGS / NOAA GOES | 23 条接收记录、1,437 个测量点 | 10:33 UTC 刷新时的滚动窗口，数值会变化。|
| CelesTrak GP active | 首次连通，后续 HTTP 403，入库 0 条 | 首次读取仅检查响应格式。再次请求前需等待至少两小时。单次重试进程的命令为 `sync-public --only gp --wait-due`，进程退出后不会自动重建。 |
| Spacebook | 项目登记的 12 个公开路径均返回 404 | 包括 entity/tle、XP-TLE、OMM 三种编码、SATCAT 五个路径、空间天气及地球定向参数。未以其他机构数据冒充该源。 |
| Space-Track | 无凭据 | GP、SATCAT、再入、TIP、公开 CDM、统计和发射场暂缺。 |
| ESA DISCOS | 无令牌 | 物体、发射、解体、运载器、分类和目标轨道暂缺。 |
| KeepTrack | 无密钥 | 编目及交会、再入、发射统计与计划暂缺。 |

新命令处理可用公开快照，受限接口仍由项目原有的鉴权工具负责。原始供应方表与公共编目分离，不覆盖用户上传记录。未启用周期性全量抓取。后续应复核 Spacebook 官方接口地址并在授权环境按原有配额同步受限接口。

验证通过 SQLite quick_check、GP 异常回滚和两小时请求间隔、跨源去重、首尾分页与空搜索。数据库检查点后 68,014,080 字节。使用 NORAD 25544、2 和 ONEWEB 关键字抽查。真实 GP 入库和完整的多源轨道筛查未通过验收。
