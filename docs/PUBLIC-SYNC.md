# SpaceSafety 多源同步计划与验收

1. 以项目接口注册表、下载配置与实际环境为准，逐项核对鉴权和连接结果。公开接口优先。没有凭据时跳过该提供方，不猜测凭据，不以历史盘点数字替代实测。
2. 轻量同步只保留当前 SATCAT、活动目标 GP、Starlink 清单、SOCRATES 快照和观测快照。禁止抓取或保存 OCM。ITC 沿用本地样本预算。按 NORAD 编号关联，区分编目记录、预报和观测。
3. 按源独立校验表头、记录数、完整性与时间。原子替换，失败继续保留上一次成功数据。不同来源的编号重合不能重复计数。保留上次成功时间、行数和失败原因。GP 请求间隔至少两小时。
4. 验收使用非星链在轨目标、历史再入记录、本地 ITC 和无结果搜索。检查分页、单一编号、时间线与观测。对照 SQLite 实测数量和磁盘增量，确认无新增 OCM，并分别报告成功、暂不可用、未配置的来源。

## v0.1.156 KeepTrack 物体编目

配置 `SPACE_SAFETY_KEEPTRACK_KEY` 后，统一调度增加物体编目和下节的五类数据，共 14 项。没有密钥时保持 8 项。单独执行以下命令时，除读取本地样本外均需密钥。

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

无 KeepTrack 密钥时只调度上表八项。Starlink 仅取清单，不下载 OCM。旧 `npm run data:schedule` 仍负责其他授权源、物体编目和重建。切换公开数据常驻进程前，先核对基础库与旧环境进程使用的 `SPACE_SAFETY_DB` 一致，待在途请求结束后停止两条旧 watch，再运行统一命令。回滚时停止统一进程，恢复 `sync-public --watch` 与 `sync-environment --watch`，保留原检查时间和租约。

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
