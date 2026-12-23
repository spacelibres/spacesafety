# 四站联合编目

Space-Track、Spacebook、ESA DISCOS 和 KeepTrack 各保留自己的字段。按 NORAD 合并，保留原始来源、不同说法和待核原因。CelesTrak 提供轨道分类与核查依据，不算第五个互补站点。日常查询直接访问本地基础库，无需先导出、更新旧主表或保存 OCM。

## 同步前检查

在项目目录执行 `spacesafety data-schedule --catalogue --status`。先看 credential_status 中 Space-Track、KeepTrack 和 DISCOS 是否已配置，再看 sources 的到期状态和 sync_block。Spacebook 走公开编目和归档。缺少认证的站点可保留原有记录，不能据此认定数据已经更新。

在本机交互终端可执行 `spacesafety data-schedule --catalogue --once --prompt`。先指定现有基础库路径 SPACE_SAFETY_DB。按提示补齐缺失的账号、口令或令牌，回车跳过。临时输入不写入配置，命令退出后失效。仅检查时把 --once 换成 --dry-run。需要定时刷新时参照 [.env.example](../.env.example) 在运行环境中配置，避免将真实值写入命令、提交或聊天记录。

## 在 Windows 上记住凭据

在基础库路径已配置的本机终端运行 `spacesafety data-schedule --catalogue --loop --windows-vault --prompt`。首次按站隐藏输入，后续启动时自动读取。空行跳过缺失项。Space-Track 先填邮箱再填口令，另外两项分别填 KeepTrack API key 和 DISCOS token。输入标签使用英文以兼容旧终端。

凭据只保存到当前 Windows 用户在本机的通用凭据。请只在信任的本机账户中使用，同一用户权限下的其他程序也可能读取。保存不代表认证通过。更换时先关闭同步窗口，在 Windows 凭据管理器的 Windows 凭据中删除相应的 SpaceSafety/catalogue/space-track、SpaceSafety/catalogue/keeptrack 或 SpaceSafety/catalogue/discos，再次启动。

可用 `spacesafety data-schedule --catalogue --status --windows-vault` 只读检查。直接使用 --prompt 不加 --windows-vault 时仍只在本次进程内使用。

## 查看缺口

```sh
spacesafety catalogue-report
spacesafety catalogue-object 25544
spacesafety catalogue-coverage
spacesafety catalogue-elements --separation
```

报告按 all、no_decay_report 和 leo 列出目标总数、分类、字段可用数、占比与待核原因。no_decay_report 表示未选出 decay_date，不能据此确认仍在轨。缺少公开分类表时 leo 为 null。分母为零时 fraction 为 null。未关联来源行在 tables 中单列。隔离来源按站点和原因计数。同一目标可有多个待核字段。

物理缺口按缺质量、缺平均硬体半径、两者都缺分组。质量检查 mass_kg、adopted_mass_kg、gcat_mass_kg 中是否存在可选值。半径使用 mean_radius 的可用结果。分类优先 object_type，缺失时取 object_class。以上均为数据覆盖统计，碰撞分析还需核实模型和历元。

## 如何读最小截面积

DISCOS 的 `attributes.xSectMin` 对应 `cross_section_min_m2`，单位为平方米。来源报告 0 时保留 0，未报告时保持空值。最小值不能代替平均截面积、雷达截面积或硬体半径。其他站点如无这项定义，可在 extended 中追溯到 DISCOS 原始候选。

## 复核有编号的对象

`spacesafety catalogue-pending identity` 按 NORAD 递增列出至少有一个站点被隔离的对象。按 next_offset 继续，例如 `spacesafety catalogue-pending identity 100`。用 `spacesafety catalogue-object 81008` 查看原始候选值和排除原因。单站冲突只影响被隔离的站，具体看 quarantine。

来源名称含 Analyst Sat 时，临时编号留在并集内供检索，同号记录都保留为证据。无法据此认定来自不同站点的记录属于同一颗卫星。即使有人工选择，也不参与字段互补或根数选择。编号大小、名称未知、缺国际编号均不单独触发这一规则。

## 人工指定字段来源

先在 catalogue-object 的 fields 中查看 evidence 和 excluded，再决定是否指定。下例仅作本地验证。每组三个参数依次为 NORAD、统一字段名、证据表名。

```sh
spacesafety catalogue-preferences --out data/review-choices.sqlite 25544 name sb_reference 25544 purpose keeptrack_object
spacesafety catalogue-report --preferences data/review-choices.sqlite
spacesafety catalogue-report --base-only
```

每次写一份完整的新文件，只含 wide_override 表的 id、field、source。source 使用 table:表名，定位来源记录，不冻结当时的值。不自动启用、不合并旧偏好、不覆盖已有文件。禁止同一编号重复指定同一个字段。创建时联合校验，目标缺失、来源不可用、字段含义不符、身份冲突、占位或不同轨道记录无法同时满足时整批失败。

CLI 和授权网页的联合证据读取进程环境变量 SPACE_SAFETY_PREFERENCES_DB。设置后替代旧偏好文件。未设置时保留 SPACE_SAFETY_WIDE_DB 和原有默认路径。旧宽表写入仍独立配置，勿将仅含偏好的文件设成应用宽表。MCP 使用主机端 SPACE_SAFETY_MCP_WIDE_DB。不要通过远程请求传入文件路径。来源偏好仅用于编目描述。

catalogue-report 默认沿用单目标选择，--base-only 强制基线，--db 指定独立快照时需另给 --preferences 才使用偏好。catalogue-build 不导出偏好。catalogue-coverage 和 catalogue-hbr 保留原始基线。来源刷新后再查 unused_preferences，失效选择不再优先。全量报告的 preferences 按选择条数统计 applied、unused、missing_object 和 outside_scope，各分组按字段列出实际生效和未生效的数量。对象已不存在的选择不分配给任何分组。

## 可选的独立快照

仅在需要离线交付给获授权的调用方时执行。指定一个新文件，保留原库。复制和校验期间请预留临时磁盘空间。

```sh
spacesafety catalogue-build --out data/review.sqlite
spacesafety catalogue-build --out data/review.sqlite --verify-only
spacesafety catalogue-report --db data/review.sqlite
```

构建用 --source 指定基础库，报告用 --db。默认按 SPACE_SAFETY_BASE_DB、SPACE_SAFETY_DATA_DIR、SPACE_SAFETY_DB 的配置查找。默认输出 data/catalogue.sqlite。核查比较当前来源库与快照的表、列、行号及值。来源更新后重新导出到新路径。已有目标或 SQLite 边车文件会阻止创建。支持 spacesafety_catalogue::Catalogue::open 只读查询，不复制写入约束、运维表、轨迹正文、人工宽表选择或下载日志。不可用作服务写库或完整备份。

npm run catalogue:build 和 npm run catalogue:report 仅为 Rust CLI 别名。历史构建与核查需加 --legacy，仅允许已知的旧列，可能含运营商联系信息及下载记录，请勿外发。历史报告默认读 data/catalogue.sqlite 的 master_object 和 master_conflict。各命令输出 JSON。

## 历史三源快照说明

下文仅保存旧版统计口径和当时数据，不代表当前四站覆盖率。

### 三层结构：观测 / 合并 / 计算

数字的来源不同，可信度不同，**不可混用**。

| 层 | 表 | 含义 | 引用时怎么说 |
|---|---|---|---|
| 观测 | `satcat` `space_track_satcat` `discos_objects` `object_physics` `object_launch_info` | 各数据源**原文**，一个源一份，互不覆盖 | 「Spacebook 说质量是 X」 |
| 合并 | `master_object` `master_element_set` `master_conflict` | 我们按优先级规则**选定**的那一个值 | 「编目认定质量是 X」 |
| 计算 | `derived_state` | 从合并值**算出来**的，可随时重算 | 「由此计算得 X」 |

`master_conflict` 记录三源打架且我们无法裁决的 54 条，不是错误，是待查清单。

### 三个数据源

| 源 | 表 | 记录数 | 定位 |
|---|---|---|---|
| Space-Track SATCAT | `space_track_satcat` | 71,198 | 身份权威：COSPAR、国家、发射场 **100% 覆盖** |
| Spacebook SATCAT | `satcat` | 72,310 | 覆盖面最广，带状态与协方差窗口 |
| ESA DISCOSweb | `discos_objects` | 71,176 | 质量与形状的**实测**来源 |
| Spacebook 物理模型 | `object_physics` | 71,074 | COMSPOC 推导模型，**唯一提供硬体半径** |
| Spacebook 发射信息 | `object_launch_info` | 69,918 | McDowell 发射记录：制造商、平台、干重、尺寸 |

### 合并优先级

| 字段 | 第一优先 | 兜底 | 理由 |
|---|---|---|---|
| 质量 | DISCOS（实测） | `object_physics` | DISCOS 覆盖仅一半，物理表补足到 98% |
| 横截面积 | DISCOS | 物理表中位值 | 同上 |
| **硬体半径** | `object_physics.hbr_mean_m` | 无 | **只有它有**；RCS 分级不是半径 |
| 形状 | DISCOS | McDowell | DISCOS 用文字，物理表用数字分类 |
| 身份 | SATCAT | — | 100% 覆盖 |

### 历史覆盖率（旧三源快照）

总数 72,311；在轨 36,570（50.57%）；已再入 35,741（49.43%）。

| 字段 | 在轨占比 | 全库占比 |
|---|---|---|
| 名称 / NORAD | 100.00% | 100.00% |
| COSPAR / 发射国 / 发射日期 / 发射场 | 96.96% | 98.46% |
| 目标分类 | 96.64% | 98.30% |
| 质量 / 硬体半径 / 横截面积 / 弹道系数 | 96.65% | 98.29% |
| 轨道类型 | 93.45% | 96.66% |
| RCS 分级 | 92.53% | 80.53% |
| 制造商 | 67.89% | 63.96% |
| 平台型号 | 60.20% | 52.91% |

**为什么统计算在轨和全库两个数**：全库百分比被 35,741 个已再入物体拉低，它们本来就不该有物理模型。
只看全库会误判为「缺三分之一」，只看在轨会掩盖历史数据缺口。

### 已知缺口（1,226 个在轨对象无物理模型）

| 类别 | 数量 | 说明 |
|---|---|---|
| Unknown（多为 Analyst Sat） | 1,143 | 未编目观测目标，**任何源都没有物理参数**，属正常 |
| Payload | 73 | 2026-10 刚发射（Starlink、鸿雁），模型尚未入库，属时间差 |
| Rocket Body / Debris | 10 | 同上 |

真正的缺口是 **73 个新发射 Payload**，随 Spacebook 更新自动补齐。

### 已修正的两处严重错误

| 问题 | 错误值 | 真实值 | 影响 |
|---|---|---|---|
| Starlink 硬体半径 | 8.83 m（实为**翼展**） | 1.14 m | 碰撞截面差 **60 倍** |
| ISS 硬体半径 | 5.0 m（RCS 分级估算） | 36.49 m | 差 14.6 倍 |
| 主库质量 | 只有 DISCOS，38,427 条 | 合并物理表，**71,075 条** | 32,648 个对象曾无质量 |
