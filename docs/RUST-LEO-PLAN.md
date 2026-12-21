# SpaceSafety 全栈 Rust 迁移与低轨环境工作计划

基线为 v0.1.97。目标是让没有 Node、npm 和 TypeScript 的干净机器通过 Cargo 构建、测试和运行完整服务，包括网页、API、计算节点、采集、命令行和发布工具。迁移期旧站只承担现有服务、对照和回滚，冻结 TS 功能开发。不得通过删功能、转发旧服务、包装 Node 或写死样本验收。

## 迁移顺序与放行条件

|阶段|交付|放行条件|
|---|---|---|
|R0 范围|锁定旧版路由、协议、数据库和使用规则，建立 Rust 工程|从旧标签可复查 22 个页面入口、22 个 HTTP 路由、3 个 RPC 和全部脚本及测试|
|R1 环境计算|每六小时跟踪 SpaceEnv，逐次验证并记录采用的提交，独立实现下表 E1 至 E6|每项单独公布数据、时间、单位、适用域、失败状态和验证证据。无输入的模型保持不可用|
|R2 数据|SQLite 兼容读写、来源客户端、缓存、配额与调度|副本验证重复同步、事务回滚、过期和网络失败。逐源核对目录、GP、ITC、事件、天气和观测。缺凭据标为未验证|
|R3 计算与节点|传播、筛查、协方差、碰撞概率、队列、分片和 gRPC|固定样本对比 TCA、距离、Pc 与独立参考，预先记录每个容差的依据。验证确定性、取消、断线、内存上限、mTLS 和协议兼容|
|R4 HTTP|认证、授权、分页、导出、轨迹、对象、运营商、事件、CDM 与模型|逐方法比较状态码、字段、单位、排序、错误和权限。禁止新增 OCM 本地存储，明确拒收上传，保留历史只读及其他格式|
|R5 网页|Rust 服务端渲染，必要的交互使用 Rust/Wasm 与 Cesium 绑定|逐页验证桌面、移动、键盘、22 种语言、VI 主题、双色 SpaceSafety 和大幅卫星背景，保留专业详情。空值与零值分开|
|R6 切换|Rust 替换工具、测试、部署及版本自检|旧测试逐项有等效覆盖，无 TS/Node 运行或构建依赖。新端口并行验收后切换 3000，验证重启与回滚，再清除旧实现|

基线清单由 git ls-tree -r --name-only v0.1.97 配合该标签 package.json 和 proto/worker.proto 复核。每次迁移记录原入口、Rust 入口、覆盖测试及未决差异。每个可独立回滚的迭代按贡献规范单独发布，不用单模块通过代替整站通过。

## R1 科学验收

|阶段|输入、输出与边界|验收|
|---|---|---|
|E1 驱动|CelesTrak SW 和 EOP 分离。保留 UTC、来源、观测/预报、质量和新鲜度，区分 Kp、ap、Ap 及不同 F10.7|真实样本核对，重复、错列、缺日、缺时段及预报不能冒充观测。EOP 只供坐标与时间转换|
|E2 大气|NRLMSISE-00 输入前日实测通量、当日居中 81 天值、七项磁活动历史、经纬高与地方太阳时|逐项核对跨日历史与窗口，分别验证 GTD7、GTD7D、温度与组分，独立参考值通过才能用于决策|
|E3 阻力|使用相对旋转大气速度、有效密度、质量、阻力系数和面积计算 SI 加速度|核对方向、尺度、零相对速度。衰减与误差须用独立留出轨迹回测。不可向 SGP4 和运营方星历重复叠加阻力|
|E4 碎片|按授权加载 MASTER 文件，按尺寸、方向、速度与暴露时间统计通量|核对单位、覆盖及积分，缺授权数据不得生成概率。与可编目目标交会事件分开|
|E5 磁场与辐射|IGRF/WMM 使用有效期内系数，AE-8/AP-8 使用原生 L、B/B0 和 MeV|核对模型参考点与有效域，历史积分通量不可解释为实时剂量|
|E6 电离层与光照|Chapman 电子密度、有限高度 TEC、遮挡、直射、反照和地球红外|验证积分边界、日照与全食。缺面板和热参数不推断功率或温度|

## 资源与运行纪律

本地预算先限定单次单点、小样本、单进程，单源输入最多 4 MiB，按需计算。只留必要驱动与摘要，禁止全星座逐秒落盘。记录耗时、内存和磁盘增量，生产容量与刷新周期待定。失败保留上次有效快照并显式标旧。新计算默认脱离运行中的筛查链路。发布前检查差异、锁文件、测试、旧版回归、Git 标签和远端一致性。

依据见 [SpaceEnv v0.1.57](https://github.com/spacelibres/STKCraft-SpaceEnv/tree/v0.1.57)、[空间天气格式](https://celestrak.org/SpaceData/SpaceWx-format.php) 与 [EOP 格式](https://celestrak.org/SpaceData/EOP-format.php)。

## v0.1.98 可复现实验

使用 Rust 2024 edition 工具链，运行 `cargo build --locked --release` 与 `cargo test --locked`。下面各行参数追加在 `cargo run --locked --release --` 后。输入文件由调用者提供，命令只读取文件、向标准输出写 JSON，失败返回非零退出码。路径指向本地 [SW CSV](https://celestrak.org/SpaceData/SW-Last5Years.csv) 和 [EOP CSV](https://celestrak.org/SpaceData/EOP-Last5Years.csv) 快照。滚动源每日变化，复核时保留抓取日期及文件摘要。

```text
weather SW-Last5Years.csv EOP-Last5Years.csv
atmosphere SW-Last5Years.csv 2026-10-01 43200 400000 0 0 12
atmosphere SW-Last5Years.csv 2026-10-01 43200 400000 0 0 12 2.2 10 500 0 7200 0
field WMM.COF 2025 89 -121 28
radiation ae8min MAP_ASCII L B_over_B0 energy_MeV
debris FILE.cpe min_diameter_m max_diameter_m
chapman 1e12 300000 50000 300000 100000 1000000
solar 7000000 0 0 149597870700 0 0 695700000 6371000 149597870700 1361
planet 6371000 6771000 237 1361 0.3 0 0.01
```

- atmosphere 依次为 UTC 日期、日内秒、大地高（米）、纬度和东经（弧度）、独立输入的地方视太阳时（小时）。可追加阻力系数、投影面积（平方米）、质量（千克）和相对共转无风大气的 ECEF 速度三分量（米每秒），禁止直接传入惯性速度。算例的几何和航天器参数是假设值。
- field 为 COF、十进制年、纬度和东经（度）、高（公里）。radiation 接受 ae8min、ae8max、ap8min、ap8max。debris 仅汇总左闭右开直径区间的 CPE 记录通量，超过 5 万条拒绝。需自备授权数据。
- chapman 为峰密度（每立方米）、峰高、标高、取样高与积分上下界（米）。solar 为同一地心坐标系观测者与太阳位置、太阳和地球半径、参考距离（米）和参考辐照度。planet 为球半径、地心距（米）、红外出射度、入射太阳辐照度、反射率、相位角（弧度）和绝对误差容限。辐照度及其容限均用 W/m²。
- 2026-12-21 抓取样本中 F10.7 最新观测为 12 月 20 日的 82.1 sfu。10 月 1 日历史算例应得到前日 93.2 sfu、居中 110.7 sfu、Ap 数组 [3,3,3,0,2,1.75,2.375]、有效密度约 2.753647e-12 kg/m³。12 月 20 日的居中窗口因包含预报必须失败。自动测试用[公开参考输出](https://github.com/st-bender/pynrlmsise00/blob/master/tests/msis_testoutput.txt)检查标准日 Ap 算例，允许相对误差 1e-5，历史七项输入的独立轨道回测尚未完成。
- [NOAA WMM2025 测试包](https://www.ncei.noaa.gov/sites/default/files/2024-12/WMM2025COF.zip)内 100 行按第 1、3、4、2 列输入 field，北东下及总场转为 nT，与第 8 至 11 列逐项比较。400 项最大偏差 0.000719 nT 以内，通过 0.01 nT 门槛。
- Windows 本地 release 可执行文件 2,253,142 字节，单次历史算例含启动约 219 ms，无数据文件写入。内存峰值待复测。当前支持离线快照和单点模型，未切换旧站，未接入自动采集、在线预警或轨道决策。E3 的衰减回测、E4 的其他 MASTER 格式与授权验证、E5 的粒子图实测及生产容量仍待完成。

本次源文件 SHA-256

- SW CSV  `150dbf975a551997851353adb6c4cc69a78993881fbe6cfd0ad782b61d9fbb4a`
- EOP CSV  `3aaa9d6c8e376a55157a4a51f95c46124bdb796736a8f021c2f7f5098896f3f0`

## v0.1.99 跟踪上游及观测入库

开发与发布前运行 `cargo run --locked -- spaceenv-check`，读取 Git 远端 main 与最高正式版本标签。每六小时本机 Codex 任务额外检查一次，依赖本机在线和可访问 GitHub。检查不会在应用启动或筛查过程中隐式更新模型。新设备需单独配置定时任务。

1. 查看输出中的 compare、最新标签、main 和实际构建提交。遇到分支领先或标签移动，分别核查 CHANGELOG、PUBLICATION.json、Cargo、src、models、接口与数据授权。未能读取远端时按未知处理。
2. 在隔离工作区用 `cargo update -p spaceenv --precise <已核对的提交哈希>` 更新候选锁文件。对比完整依赖树及数据字段、坐标系、时间、单位、质量标记和故障语义。记录可调用能力、需要的新适配与风险。未通过的升级留在隔离区，现有服务继续使用已验证构建。
3. 通过 cargo fmt、Clippy、Rust 测试、真实快照回算、适用的独立参考、旧站回归和发布检查后按贡献规范发布。构建时只读 Cargo.lock，结果包含实际 SpaceEnv 版本和 SHA。
4. 已核对 [v0.1.57 到 v0.1.58 的变更](https://github.com/spacelibres/STKCraft-SpaceEnv/compare/v0.1.57...v0.1.58)。Rust 模型源码无变更。GOES MPS-H 五望远镜的电子和质子差分通量读取在上游 Python 模块。Rust 迁移待验证五分钟时间窗、能量校准、通道质量与不确定度、每 MeV 每平方米换算因子 10⁷，不从差分通量直接输出剂量。

### 导入真实快照

构建需要 SQLite 开发库。Windows GNU 可将 [SQLite 官方 x64 DLL](https://sqlite.org/download.html) 解压目录设为 SQLITE3_LIB_DIR 并加入当前进程 PATH，运行时确保 DLL 可加载。验证环境使用 SQLite 3.55.0。Linux 使用发行版 SQLite 开发包及 pkg-config。

明确设置 SPACE_SAFETY_DB 指向现有数据库。运行 `cargo run --locked --release -- import-environment SW-Last5Years.csv EOP-Last5Years.csv`。命令不访问网络。先在测试库确认，再用于真实库。检查环境页及 environment_snapshot 中的最后观测日期、导入时间、文件 SHA-256 与行数。时间均为 UTC，最后观测日期不保证为今天。重复的摘要跳过写入，较早截止日期或任一来源失败时两份数据一起回滚。命令只增补或修正观测，不删除原有历史。F10.7 质量标志只表示该日通量，居中均值可能含预报，历史密度仍逐日检查窗口。

## v0.1.100 联网同步与数据库回算

将 SPACE_SAFETY_DB 设为现有 SpaceSafety 数据库路径。Windows GNU 需配置 MinGW 的 dlltool、as、SQLite DLL 和系统信任库，Linux 需要 SQLite、OpenSSL 开发包与 pkg-config。所有命令由 Cargo 直接构建运行。

```text
cargo run --locked --release -- sync-environment
cargo run --locked --release -- sync-environment --watch
cargo run --locked --release -- atmosphere --db 2026-10-01 43200 400000 0 0 12
```

首行执行单次到期检查，失败或退避时保留最后有效数据、打印各源状态并返回非零退出码。第二行是可选常驻模式，每 15 分钟唤醒一次，Ctrl+C 结束。未注册系统启动项。两个来源分别提交，网络请求不持有写锁。默认每源 1440 分钟后才联网，遵循 data_sources.enabled 及 refresh_minutes，5 分钟回收中断任务，失败退避 15 分钟。来源独立，需同一批次全部成功时继续使用离线 import-environment。

第三行只读 SQLite，精确取 UTC 日前后各 40 日实测驱动，输出实际输入窗口的摘要。居中平均值需要后续观测，所以这个入口用于历史回算。上游修订时仅变更有差异的行，窗口中撤回观测资格的日期从派生输入表移除，不改旧站历史记录。任意日期数据缺失均不可用于该窗口的回算。两个数据源一致性、时效判定与公开地址见 [数据源盘点](DATA-SOURCES.md)。

### SpaceEnv v0.1.59 评估

[上游版本差异](https://github.com/spacelibres/STKCraft-SpaceEnv/compare/v0.1.58...v0.1.59) 涉及 GOES 科学模块、文档和版本记录。Rust 模型源码及依赖没有变化。隔离目录升级到 07032ae 后同一历史密度样本的相对误差在 1e-10 内，WMM 对照最大绝对差仍为 0.000719 nT 以内。

`cargo run --locked --release -- goes-brf 0 1 0` 是几何自检。参数为经质量确认的 GOES-16 本体坐标系磁场三分量（nT），例子中的单位向量仅用于检查方向。按[上游仪器约定](https://github.com/spacelibres/STKCraft-SpaceEnv/blob/v0.1.59/models/goes_science/README.md)区分电子与质子五个望远镜，入射速度方向与向外视轴相反，名义半锥角 15 度。缺分量或零向量不可用。这里不读取 NetCDF，不判断姿态状态或反演角响应，不把向量的模视为独立发布的平均场强，也不将 GOES 的结果外推为某个低轨目标的局部环境。

## v0.1.101 公开同步

原 tools/sync-public.ts 与 tools/sync-observations.ts 已由 Rust sync-public 和 sync-public --only observations 接管。验收命令、限额和未验证项见[公开同步记录](PUBLIC-SYNC.md)。旧版解析器仍用于对照测试。上游 [v0.1.59 至 v0.1.61](https://github.com/spacelibres/STKCraft-SpaceEnv/compare/v0.1.59...v0.1.61) 的变化包括历史辐射差分通量和最终 EOP 坐标旋转，Rust 模型源码不变。候选版本 01af81a 隔离回放通过，参考密度 2.75364671947288e-12 kg/m³，WMM 最大差小于 0.000719 nT。新增 Python 模型尚未接入 Rust。

## v0.1.102 低轨传播基线与回测验收

1. Rust 实现 EME2000 状态的二体加 J2 传播。用旧内核 30 秒步长对照一小时，位置差小于 1e-6 km、速度差小于 1e-9 km/s，给不同浮点运算顺序留出余量。独立用赤道圆轨道解析周期检查 5 秒步长一周位置差小于 0.1 m，约束积分截断误差。验证逆向、尾步和无效状态。
2. 从只读库逐条读取已有 ITC blend 星历，校验时间、间隔、坐标系与完整性。全程不下载，不写轨迹。每条只用首状态预测，按 10 分钟、1、6、24、48 小时精确匹配后续样本，输出位置差、参考 RTN 分量和速度差。8 条样本应得到 40 组，缺失、越界和截断必须显式报错。
3. 数据来自同一份运营方星历。差异只用于度量与原星历的偏离，不推断实测误差、阻力、衰减或碰撞概率。独立观测验证仍待完成，保持现网筛查不变。

### 回测记录

设置 SPACE_SAFETY_DB 指向已有 SQLite 库，执行 `cargo run --release --locked -- itc-backtest`。此命令仅接受带完整协方差块的 blend 文件，单条上限 4 MiB，最多 64 条。排序仅使用元数据。协方差只校验字段数量和有限值。每条输出文件 SHA-256、起始 UTC 和采样步长，RTN 正向为预测减参考。

2026-12-20 UTC 起报的 8 条 Starlink 星历各有 4,321 个状态，跨度 72 小时。使用相同初值和 5 秒步长，对照旧解析器与传播内核，40 组位置差范数的最大差异为 0.055 mm 以内，速度差范数的最大差异小于 6.2e-8 m/s。

|预测时长|对运营方星历的位置偏差中位数（m）|范围（m）|
|---|---:|---:|
|10 分钟|32.72|15.23–58.00|
|1 小时|409.65|70.04–1,600.70|
|6 小时|2,549.55|698.42–6,750.77|
|24 小时|6,937.18|1,152.90–22,872.54|
|48 小时|12,449.82|3,938.19–43,718.40|

本组数据没有独立定轨真值、机动记录或目标弹道参数。结果不足以判定偏差成因，不能作为长弧避碰决策依据。

### SpaceEnv v0.1.62 评估

发布前检查发现 [v0.1.61 至 v0.1.62 的变化](https://github.com/spacelibres/STKCraft-SpaceEnv/compare/v0.1.61...v0.1.62)。上游已移除独立 Python 原型。此前记录的 GOES 科学文件读取、地理辐射计算、T96、极光原型等不能视作当前 Rust 接口。后续跟踪以公开 Rust API、调用测试、数据许可和数值对照为准。Rust 只为 BoundaryError 增加标准错误接口，计算方法与依赖树未变。隔离候选 5ec0a6e 通过 33 项测试，2026-10-01 历史密度样本为 2.75364671947288e-12 kg/m³，WMM 400 个比对值最大绝对差小于 0.000719 nT。已更新 Cargo.lock。
