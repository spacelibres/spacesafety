# SpaceSafety 多源同步计划与验收

1. 以项目接口注册表、下载配置与实际环境为准，逐项核对鉴权和连接结果。公开接口优先。没有凭据时跳过该提供方，不猜测凭据，不以历史盘点数字替代实测。
2. 轻量同步只保留当前 SATCAT、活动目标 GP、Starlink 清单、SOCRATES 快照和观测快照。禁止抓取或保存 OCM。ITC 沿用本地样本预算。按 NORAD 编号关联，区分编目记录、预报和观测。
3. 按源独立校验表头、记录数、完整性与时间。原子替换，失败继续保留上一次成功数据。不同来源的编号重合不能重复计数。保留上次成功时间、行数和失败原因。GP 请求间隔至少两小时。
4. 验收使用非星链在轨目标、历史再入记录、本地 ITC 和无结果搜索。检查分页、单一编号、时间线与观测。对照 SQLite 实测数量和磁盘增量，确认无新增 OCM，并分别报告成功、暂不可用、未配置的来源。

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
