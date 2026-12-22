# SpaceSafety 主数据库

## 执行与资源

使用 Rust CLI 读取本地 SQLite。输入使用 `SPACE_SAFETY_BASE_DB`、`SPACE_SAFETY_DATA_DIR` 下的基础库，或单库 `SPACE_SAFETY_DB`。默认单库为 `data/spacesafety.sqlite`。命令不联网，不读取轨迹正文，不修改源表。

```shell
spacesafety master-build --report
spacesafety master-build --check
spacesafety master-build --check --skip-orbits
spacesafety master-build
```

- `--report` 只读当前已经发布的表，返回目标、物理量、星历、声明、冲突和派生行数，按方法类别与冲突字段分组。首次建表前使用 `--check`。
- `--check` 按编号逐条预演，不建表、不写入，不等于写入性能测试。两种只读模式互斥。
- 无只读参数时，用一次 SQLite 即时事务重建五张结果表，核对写入数后提交。源表为空或写入出错会回滚。写入期间会占用写锁，需为结果、索引及日志预留空间。来源缺表时按可用数据构建，发布前应预检覆盖，避免因缺源丢失旧结果。
- `--skip-orbits` 跳过两类轨道摘要。仍生成覆盖、来源统计和冲突。写入时旧轨道摘要也会清除。
- 兼容入口 `master:build`、`test:master` 调用 Cargo。独立构建可运行 `cargo test --release --locked --manifest-path app/Cargo.toml --bin spacesafety master::` 和 `cargo test --release --locked --lib catalogue::master`。

## 数据分层

| 表 | 用途 |
|---|---|
| `object_field_claim` | L0 字段声明。每条记录带来源、原字段、数值或文本、单位和登记时间。登记时间是本次合并时间。 |
| `master_object` | L1 身份与物理属性。按 NORAD 编号合并，`value_sources` 记录所选提供方。 |
| `master_element_set` | L1 轨迹选择。只引用已存在的轨迹 ID，保留来源、历元、覆盖小时和备选来源。 |
| `derived_state` | L2 计算结果。引用时同时给出来源、单位、算法、输入指纹和计算时间，禁止当作实测值回写。 |
| `master_conflict` | L3 需复核的差异。保留双方值、阈值解释与未决状态。 |

授权来源的使用及再分发仍受相应许可约束。本地合并不会赋予额外发布权限。

## 身份与取值规则

对象集合取 Spacebook SATCAT、物理和发射表、DISCOS、Space-Track 和 CelesTrak 编目及 GP、本地 objects 的有效编号并集。同一 NORAD 多条 DISCOS 时优先 updated_at 较新者，再按 discos_id 升序。一个提供方每字段保留一条声明。来源缺失留空。多来源有冲突时应同时查询 `master_conflict`。

| 字段 | 取值先后顺序 |
|---|---|
| 名称 | Spacebook SATCAT、DISCOS、CelesTrak SATCAT、Space-Track SATCAT、CelesTrak GP、Space-Track GP、NORAD 占位。Spacebook 与 DISCOS 名称差异记录到别名。 |
| 类别 | DISCOS、Spacebook SATCAT、Space-Track、CelesTrak 的首个可识别类别，归一为 11 类。保留粗分类。 |
| COSPAR 编号 | DISCOS、Space-Track、CelesTrak |
| 质量和平均横截面积 | DISCOS 正值优先，缺失时使用 Spacebook 物理表正值。面积回退值是中位数，原字段见声明表。 |
| 跨度和直径 | 物理表、发射记录。硬体半径仅取物理表。 |
| 编目周期、倾角、远近地点 | Space-Track、Spacebook SATCAT、CelesTrak。零度倾角有效。 |
| 实际衰减日期 | Spacebook SATCAT、Space-Track、CelesTrak。DISCOS 预测单独登记。 |

`maneuverable` 沿用历史分类估计，只有 Payload 置 1。该值无法证明当前工作状态或变轨能力。协方差时间窗也不能证明协方差可用。物理量的零和负值保留在声明中，不用于正值物理字段。

## 轨迹和派生量

优选顺序为历史 Starlink OCM、ITC、Space-Track、Spacebook Entity TLE、Spacebook OMM、Spacebook XP TLE。只读元数据，排除 hypothetical，拒绝归属异常。同源先选较新历元，再选长弧，最后按 ID 升序。运营商 OEM 不归类为 OCM。保留旧库的 tle 和 omm 来源映射。该选择不改变筛查服务使用的 `catalog`，不触发任务。

- `coverage` 记录轨迹起始历元距计算时刻的小时数和覆盖时长。负年龄代表未来历元。
- `source-agreement` 记录 object_sources 中的来源行数和质量、面积可用标记。此数与 master_object 中的身份来源数分别统计。
- `orbit-summary` 使用同来源、同历元的平均根数。object_sources 按毫秒匹配，Space-Track 双行与数值根数允许 1 毫秒舍入差。
- `gp-summary` 在优选轨迹没有可计算的平均运动时独立生成。选择不晚于计算时刻的最新 Space-Track 或 CelesTrak GP，同历元优先 Space-Track，另存 epoch_ms。没有时间新鲜度保证，不能据此宣称当前安全。
- 轨道周期由每日圈数换算，半长轴使用二体开普勒关系，高度取半长轴减 6378.137 千米。该近似高度无法替代瞬时位置或近地点高度。
- `input_hash` 是同组计算输入的 SHA-256 指纹。历元年龄还计入计算时刻。重新合并时冲突 ID、时间以及到达截止时刻的快照选择可能变化。

## 冲突和查询

实际衰减日期与 DISCOS 预测相差超过 7 天、SATCAT 倾角与优选轨道相差超过 0.5 度时记录未决冲突。阈值相等不触发。无可比数据也不会产生冲突，零冲突不能视为全面一致。

```sql
SELECT * FROM master_object WHERE norad_id = ?;
SELECT * FROM master_element_set WHERE norad_id = ?;
SELECT field, claims_json, resolution FROM master_conflict WHERE norad_id = ?;
SELECT kind, source_id, field, value_num, unit, method, input_hash, computed_at
FROM derived_state WHERE norad_id = ? ORDER BY kind, source_id, field;
```

旧版样本曾包含 72,311 个对象、32,823 条轨迹选择、446,694 条派生量和 54 条冲突。不同时间与来源的实库覆盖不可直接对比，当前数量以本机报告为准。
