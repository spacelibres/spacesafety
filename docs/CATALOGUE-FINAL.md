# 卫星编目库定稿

**历史基线 v0.1.63，数据基准为 2026-10-30。自 v0.1.199 起按以下四站合并目标继续迭代。**

## 四站编目合并目标

一个对象在同一编目库中应能读到四站各自提供的所有编目参数。Space-Track、Spacebook、ESA DISCOS 和 KeepTrack 是四个提供方。sbsup 属于 Spacebook。历史 157 列宽表是兼容视图的字段范围，不能代表四站全部字段。下文旧版数量和缺口仅作基线。

- 对象取并集。按可靠 NORAD 编号关联，核对国际编号和来源内部 ID。临时编号、缺号、重号或标识冲突单列待核，保留各站记录，禁止按名称猜测或最后一行覆盖。
- 字段也取并集。相同物理意义和单位才允许互补，保留原值、原单位、来源字段、历元或采集时间、质量说明和选择依据。优先保留仍有效的人工选择。仅一个站有的参数也要能查询。未知字段标记待映射，禁止静默丢弃。原始字段只存一次，使用索引和视图提供统一查询，禁止写入 OCM。
- 分开发射质量、干质量和估计质量，分开雷达截面积、几何截面积和硬体半径。保留有意义的零值。未知、占位、失效和冲突分别标记。不同历元的轨道根数按整组选择，避免拼成不存在的轨道。
- 对照每站实际编目响应、入库表和统一读取结果逐字段核验。输出每站独有、补入、冲突、未映射和仍缺失的数量，按全量和在轨 LEO 分开统计。用单站独有值、跨站互补、冲突和重复同步验证。上游不可用需单列，不能把缺少上游数据记作完整验收。

### KeepTrack 无编号关联规则

- 新到 TLE 的固定五位编号按 [Space-Track Alpha-5](https://www.space-track.org/documentation) 解析。A0000 至 Z9999 表示 100000 至 339999，跳过 I 和 O。未知编码保留待核。旧投影没有保留 TLE，不能据此断言零编号的形成原因。
- 对现存 norad_id 为 0 的 KeepTrack 记录，仅在完整国际编号唯一、Space-Track 编目、Spacebook 参考表与 CelesTrak SATCAT 三张表双向唯一且一致、KeepTrack 没有同编号或同国际编号的其他行时，允许查询时关联。不同记录不得靠名称合并。保留原始 0 和关联依据，不能把推导编号算成本站实测字段。
- 冲突、缺证据、重叠或不完整编号保留待核。只读融合和覆盖审计共享判断，不改动基础表、轨道和传播输入。

### 按对象联合读取

以基础库中四站的已登记字段为输入，按 NORAD 查询，动态生成带候选值与选择依据的对象，不复制整库。重复来源行、国际编号矛盾或 Spacebook 内部 ID 不符的来源需隔离。保留被隔离的证据，禁止用其补值。Space-Track 有唯一国际编号时用它核对其他站，否则遇到冲突停止自动选择。有效的同语义人工选择优先。仅供编目描述，不得据此拼接轨道或替代碰撞计算输入。

### v0.1.206 历史关联复核

- 本地 1,412 行零编号均有互异国际编号。三张参考表一致指向 1,412 个目标，其中 1,410 个为六位编号。缺少原始 TLE，不能证明每条历史记录的解析过程。
- 1,349 行通过唯一性和身份校验，含在轨 LEO 1,291 行。逻辑读取中 KeepTrack 覆盖从 34,065 个编号增至 35,414 个，在轨 LEO 从 27,321 个增至 28,612 个。全量与 LEO 的分母未变，分别新增 3,695 和 3,553 个原本缺少可用值的字段。LEO 增量包括来源 1,291 项、类型 1,291 项、归属 846 项和运载工具 125 项，未补齐质量或直径。
- 其余 63 个国际编号与 68 条已编号 KeepTrack 行重叠。1 条已编号行也得到三表支持，保留原有行，不覆盖。另 67 条已编号行未在 Space-Track 和 Spacebook 参考表中找到对应 NORAD，暂不重定向。
- 已编号来源仍有 3 个目标发生国际编号冲突。两处隔离 KeepTrack，另一处缺少 Space-Track 锚点，同时隔离 KeepTrack 和 Spacebook。后续应查阅更新的原始编目记录，再决定是否解除隔离。

### v0.1.205 四站投影查缺基线

2026-12-23 在本地快照执行 [catalogue-coverage](RUST-API.md#四站编目覆盖与查缺)。四站有效编号并集 72,911 个，其中 29,233 个符合在轨 LEO 口径。其余包括已报告再入 35,958 个、轨道高度不在 LEO 的 5,857 个、其他中心天体 321 个、缺高度 333 个及未匹配公开 SATCAT 的 1,209 个。无仅在公开 SATCAT 出现的有效编号。缺高度和无匹配项不能直接判定为非 LEO。

下表中，独有与补入按目标和语义字段的组合计数。独有表示该字段只有本站提供可用候选。补入表示该站对应表有行有列且身份通过，但该字段没有可用值，其他站可提供。未覆盖的整站或整表不计入补入。

| 提供方 | 全量编号 | 独有 | 补入 | LEO 编号 | LEO 独有 | LEO 补入 |
|---|---:|---:|---:|---:|---:|---:|
| Space-Track | 71,702 | 474,358 | 764 | 29,233 | 178,038 | 38 |
| Spacebook | 72,818 | 2,853,410 | 7,673 | 29,233 | 1,148,477 | 7,175 |
| KeepTrack | 34,065 | 222,166 | 666 | 27,321 | 179,148 | 499 |
| ESA DISCOS | 0 | 未验证 | 未验证 | 0 | 未验证 | 未验证 |

- 112 个登记投影语义键中，99 个有可用值。全量有值 4,541,435 项，缺值 3,624,597 项。LEO 有值 1,979,351 项，缺值 1,294,745 项。缺值含不适用项、未取得的数据和所有候选均被排除的情况，不能据此断定源站缺失。Spacebook 明细 CSV 的 56 条无直接投影路径仍用于交叉核对。
- 全量跨站文本差异 168,975 项，LEO 为 72,808 项。LEO 组 中的 7,175 项 Spacebook 补入有 7,170 项是 motor。保留原文，对格式、时间、代码体系和单位差异仍需逐项核验。
- 全量有 3 个编号涉及来源隔离，LEO 组为 0。KeepTrack 另有 1,412 行未关联有效编号。DISCOS 对象表为空，不能据此验收四站完整性。分类和字段差异均基于本地快照，不作为实时碰撞判断依据。

### Spacebook 字段回放

按 NORAD 关联编目与详情，按 COMSPOC_ID 关联状态和时间范围。保留原始日期文本、精度标记、GCAT 字段、来源编号和时间。详情 CSV 为独立比对输入，避免重复写入同源明细。完整回放使用独立来源表，不覆盖旧 satcat 和传播用 sb_catalogue。必须在同一事务发布全部来源表，冲突拒绝合并。先验证真实副本，再向本机缺失数据的库显式装载。

### v0.1.200 字段清点基线

使用 [catalogue-fields](RUST-API.md#四站字段清点) 核对 2026-12-22 的本地编目原件。230 条定义按 109 个语义键组织，同一键可出现在多个格式及表中。未发现清单外的原件路径或业务列。

|Spacebook 原件|记录数|不同字段路径数|
|---|---:|---:|
|编目 CSV|72,818|17|
|明细 JSON|71,674|59|
|明细 CSV|71,674|56|
|补充 JSON|72,818|10|

Spacebook 原件有值的语义键中，23 个缺少本地映射列，包括总质量、轨道质量、质量与尺寸标志、中心天体等。另有 52 个在受检基础表中存在对应列但没有值，包括协方差时间范围、参考星历时间范围和各类半径。两个计数仅针对当前实例的 Spacebook 基础表，不代表其他站点也缺少这些信息。

Space-Track 基础表 71,702 行，KeepTrack 35,477 行，DISCOS 对象表为空。三站均缺可供原件对照的编目文件，无法据此确定它们有多少字段未入库。Spacebook 的 SATCAT JSON 也缺少原件。空的缺口列表不能用作完整性证明。

当前 --projected 验证对象并集和旧宽表重建。四站全字段合并的执行与验收见 [Rust 工作计划](RUST-LEO-PLAN.md)。

本文件是卫星编目数据库的**唯一权威说明**。后续任何改动必须先改本文件。

其他 `docs/CATALOGUE-*.md`、`docs/KEEPTRACK-*.md`、`docs/WIDE-CATALOGUE.md`
是各自测量时刻的分析记录，**不是定稿**；与本文件冲突时以本文件为准。
全部已知缺口的索引见 [`docs/GAPS.md`](GAPS.md)。

---

## 一、定稿结论

以下为历史验收状态。

| 项 | 定稿值 |
|---|---|
| 宽表行数 | **72,435** |
| 宽表列数 | **157** |
| 来源数 | **5** |
| 分类表行数 | **72,435**（与宽表零缺口）|
| 三维模型 | **299**（NASA 257 + Spacebook 42）|

历史版本保留的两个缺口见第六节，后续按四站目标复核。

---

## 二、五个数据源

| 源 id | 机构 | 对象数 | 定位 |
|---|---|---|---|
| `spacetrack` | 美国太空军第 18 太空防御中队 | 71,228 | 美国官方基准编目 |
| `spacebook` | AGI/STK + ComSpoc | 71,193 | 商业推导物理模型 |
| `discos` | 欧空局 ESA | 71,176 | 科研实测数据 |
| `keeptrack` | keeptrack.space | 33,997 | 主要贡献直径字段（`keeptrack_object` 原表 35,198 行，能对上 NORAD 的 33,997 个）|
| `sbsup` | Spacebook 分析型目标 | 1,112 | 无编目号的临时编号目标 |

覆盖数口径：宽表里该源任一列非 NULL 的对象数，2026-11-02 实测。`keeptrack` 从 34,006 降到 33,997 是物体再入（原表 35,203 → 35,198），不是丢源。

**来源集合差异（已查清，非缺陷）：**

| 来源 | 独有对象 | 性质 |
|---|---|---|
| Space-Track | 6 | 2026 年新发射，其他源尚未同步 |
| Spacebook | 0 | — |
| DISCOS | 1 | NORAD 69475，CZ-5 上面级 |
| KeepTrack | 0 | 682 个「独有」实为分析型目标 |

---

## 三、数据库文件

| 文件 | 大小 | 内容 | 是否入库 |
|---|---|---|---|
| `data/catalogue.sqlite` | 238 MB | 各源原样表 + 分类表 + 事件表 | 否（`data/*` 已忽略）|
| `data/catalogue-wide.sqlite` | 48 MB | 宽表 72,432 × 157 | 否 |
| `data/archive/` | 约 480 MB | 各源原始抓取文件（JSON/CSV）| 否 |
| `data/models/` | 781 MB | NASA 257 个 `.glb` + 257 张预览图 | 否 |

**仓库只存代码，不存数据。** `*.sqlite` 已全局忽略。

---

## 四、宽表结构

一个对象一行，每个字段并排保存各来源原值，另有一列记录采用哪个。

```sql
catalogue_wide (
  norad_id INTEGER PRIMARY KEY,

  mass_kg__spacetrack REAL,  mass_kg__spacebook REAL,  mass_kg__discos REAL,
  mass_kg__keeptrack REAL,   mass_kg__sbsup REAL,
  mass_kg__chosen     TEXT,   -- 来源名，或 NULL

  ...
)
```

**`__chosen` 存的是来源名，不是值。** 取值：`spacetrack` / `spacebook` / `discos` /
`keeptrack` / `sbsup` / `NULL`。

字段清单（26 个）：

```
name                cospar_id           object_class        country
launch_site         launch_date         decay_date          inclination_deg
period_min          apogee_km           perigee_km          rcs_size
mass_kg             hard_body_radius_m  cross_section_avg_m2 cross_section_max_m2
cross_section_min_m2 span_m             diameter_m          ballistic_coefficient
shape               manufacturer        bus                 orbit_type
dry_mass_kg         length_m
```

26 × 5 + 26 + 1 = **157 列**。

---

## 五、分类表

`object_classification`，72,432 行，与宽表一一对应（双向差集实测均为 0）。

| 维度 | 取值 |
|---|---|
| `country` | 发射国/地区代码 |
| `constellation` | Starlink 12,972、Cosmos 13,358、Iridium 859、Planet 692 等 |
| `operator` | 运营方 |
| `purpose` / `purpose_group` | 通信 8,629、对地观测 672、技术试验 444 等 |
| `regime` | LEO / MEO / GEO / HEO / UNKNOWN |
| `regime_basis` | `computed`（由远近日点算）/ `stated`（来源声明）/ `unknown` |
| `bus` | 平台型号 |

**轨道类型分布：**

| 类型 | 数量 |
|---|---|
| LEO | 64,921 |
| HEO | 3,459 |
| GEO | 1,792 |
| MEO | 1,743 |
| UNKNOWN | 520 |

---

## 六、两个已知缺口（定稿：不补齐）

### 6.1 轨道类型 UNKNOWN 520 个

缺 apogee/perigee，且无任何来源声明轨道类型。

**不补齐的理由：** 只能靠名称猜测，猜错会直接污染分类统计，且猜测值与实测值无法区分。

### 6.2 硬体半径在轨缺失 1,539 个

总缺口 33,737（46.6%），但其中 **32,198 是已再入对象**，不影响在轨计算。

在轨 1,539 个的构成：

| 类别 | 数量 | 能否补齐 |
|---|---|---|
| 分析型目标 | 1,111 | **不能**——身份未知，不会有物理模型 |
| Space-Track 有记录 | 337 | 上游无模型 |
| 仅 KeepTrack/DISCOS 有 | 91 | 无模型来源 |

337 个候选者中可用其他字段推算的：**2 个**（KeepTrack 直径或横截面积），见
`tools/hbr-gap-candidates.ts`。

**为什么 Spacebook 有记录也没半径**（抽查 NORAD 51/52/53/115/119）：

```
name__spacebook               = "ECHO 1 DEB (MYLAR OBJ)"
hard_body_radius_m__spacebook = NULL
mass_kg__spacebook            = NULL
```

质量与半径**同时为空**，是上游未建模，不是解析丢失。

**不补齐的理由：** 现有四个数据源里没有这些数据。要补只能引入新的模型数据源。

---

## 七、重建流程

### 7.0 每日刷新（首选：一条命令）

```bash
spacesafety daily-refresh            # 按各源节奏抓取 + 入库 + 宽表 + 分类 + 事件
spacesafety daily-refresh --force # 重建基础表，仍遵守冷却和配额
```

顺序是**下载 → KeepTrack → 入库 → 宽表 → 分类 → 事件**，每一步都验证过；
脚本会打印刷新前后逐表行数，行数变少会显式告警，宽表与分类表不一致直接失败。

自动化形式：`spacesafety data-schedule --archive --once`（systemd timer 每 10 分钟触发一次），
它按**各源自己的更新频率**决定抓什么，见 `docs/DATA-SOURCES.md` 的频率表。

**不要把 `npm run catalogue:build` 放进这条流程。** 它用工作库（`data/spacesafety.sqlite`）
重建 `data/catalogue.sqlite`，而 `keeptrack_object` 等表**只存在于后者**，重建后即丢失
（2026-10-30 实测踩到：35,203 行被清空，需重跑 `keeptrack:sync` 才能恢复）。
`catalogue:build` 的用途是"生成对外发布的小库"，不是日常刷新的一步。

### 7.1 从归档重建（不重新下载）

编目库可完全从归档重建，顺序不可颠倒：

```bash
# 1. 各源原样表（从 data/archive 读入）
spacesafety sources-load

# 2. 宽表（五源并列，157 列）
spacesafety wide-build

# 3. 分类表（必须在上一步之后）
spacesafety catalogue-classify --wide --apply

# 4. 三维模型
npx tsx tools/models-sync.ts            # NASA 257
npx tsx tools/models-restore-spacebook.ts  # Spacebook 42（需已有 spacebook_model）

# 5. 验证
npm run test:wide
npm run check
```

**第 2 步与第 3 步的顺序不能颠倒**：带 --wide 的分类命令使用宽表的对象集合。
**`catalogue-classify --wide --apply` 在事务中替换分类并验证标识集合**，
中途失败会回滚，保留原分类。

---

## 八、核查脚本（只读）

```bash
npx tsx tools/catalogue-source-overlap.ts    # 各源覆盖数、重叠分布
npx tsx tools/keeptrack-only-explained.ts    # KeepTrack 独有对象是否都是分析型目标
npx tsx tools/keeptrack-only-wide.ts         # 从宽表视角看单源对象
npx tsx tools/hbr-gap-audit.ts               # 硬体半径总覆盖
npx tsx tools/hbr-gap-detail.ts              # 半径缺口按分类/来源分布
npx tsx tools/hbr-gap-candidates.ts          # 337 个候选者能否推算
```

---

## 九、踩过的坑（必须记住）

### 9.1 统计口径：必须查该源全部列

判断「某来源有没有这个对象」，**必须检查该来源在宽表的全部 26 列**。

第一次只用 `name` / `cospar_id` / `inclination_deg` 三四列，报出 90 个「四源全空」。
实际 Spacebook 持有它们的名字，只是名字在没被检查的列里。

### 9.2 构建失败必须看完整日志

重建宽表时 `SOURCES` 里的 `sb-supplemental` 未替换成 `sbsup`，列名带连字符导致
SQL 语法错误。因为只看了 `grep` 过滤后的输出，**宽表被 DROP 后没建出来，一度为空**。

**改 SQL 或列名后，必须先 `SELECT COUNT(*)` 确认行数，再用 grep 过滤。**

### 9.3 CSS 变量名

`--color-accent` 是 VI token 定义的真名，**不是** `--accent`。CSS 对未定义变量不报错，
只会让整条声明失效。批量替换已造成三次事故。

### 9.4 相对路径的 ATTACH

SQLite 的 `ATTACH DATABASE '相对路径'` 相对于**主数据库文件所在目录**解析，不是当前工作目录。
核查脚本曾在仓库根目录建出一个 0 字节的 `catalogue-wide.sqlite`。

**脚本里一律用 `resolve()` 转绝对路径。**

### 9.5 分析型目标的号段不唯一

分析型目标分布在三个号段（80xxx / 270xxx / 290xxx），共 1,112 个。
曾只筛 `norad_id >= 270000`，得到 429 个，漏掉的 683 个让 KeepTrack 看起来独有一批未知目标。

**筛选条件是 `name LIKE '%Analyst Sat%'`，不是号段。**

### 9.6 两张模型表

`spacebook_model`（Spacebook 目录，42 条）与 `model_asset`（UI 读取，NASA 257 条）
是两张表，长期没有桥接，模型库报表 299 实际只有 257。
现在由 `tools/models-restore-spacebook.ts` 补齐，但 Spacebook 的 `.glb` 文件本身不在本地。

---

## 十、定稿后允许的改动

以下改动**不改变编目数据**，允许进行：

- 新增核查脚本
- 修复页面渲染或查询错误
- 补充 i18n 文案
- 新增数据源（需先改本文件，并重新评估第二、六节）

以下改动**必须重新评审**：

- 修改宽表的 `SOURCES` 或字段清单（会改变 157 列结构）
- 修改分类规则
- 引入外部数据源补齐第六节的缺口
- 改变 `__chosen` 的默认来源偏好
