# Space Safety 项目规则

本文件是项目的**约束性规范**。任何代码改动、提交、发布都必须满足这里的条款；
与之冲突的实现不予合入。规则的修改本身也需要走版本流程，并写入 `CHANGELOG.md`。

规则更新于 0.1.171，执行 [Rust 迁移计划](docs/RUST-LEO-PLAN.md)。

## 1. 技术栈（硬性）

全栈统一 Rust，以便直接复用 SpaceEnv 模型，并对高计算负载做可复现的实测。新代码、页面、测试与工具均用 Rust。旧版 TypeScript、Next.js 和 Node 工具冻结为兼容及验收基线，按功能迁移，切换后移除。禁止新增 TS 业务或用 Rust 包装旧运行时交付。
根包 spacesafety 是纯 Rust 库，默认构建只编译库。公开接口使用命名结构体、枚举、明确的单位和错误类型。除 Wasm 必需的互操作之外，不新增其他语言实现。数据库、网络、CLI、MCP 和 gRPC 依赖留在调用方，不能由核心库反向引用。改动公共接口时同步 Rust 示例、MCP 工具和 skills/spacesafety，独立 Cargo 项目离线验证。

保留 SQLite 和 SPACE_SAFETY_DB、spacesafety.worker.v1 gRPC、SpaceEyes、VI 样式与多语言契约。Rust 使用结构体、枚举、trait 与 impl 承载下述类型职责。

## 2. 面向对象开发模式（硬性）

本项目采用**面向对象设计**。判断标准不是「用了多少 class」，而是**职责是否有类型承载**：

1. **有状态的横切能力必须封装为类**，不接受散落的函数 + 模块级可变变量：
   - 外部服务客户端（Space-Track、星历下载、Starlink 摄入）→ 类，持有会话/重试/凭据
   - 计算内核（筛查、传播、剪枝）→ 类或不可变值对象，输入输出都是类型
   - 数据库访问、缓存、连接池 → 类
   - 命令行工具 → 一个 `Command` 类，`run(argv)` 返回退出码
2. **数据用值对象 / 接口表达**，不用裸对象字面量在模块间传递未命名结构。
3. **继承只用于真正的 `is-a`**；复用优先组合。现有 `extends Error` 的错误层次是正确用法。
4. **禁止**：单例可变全局状态（环境变量读取除外）、模块级 `let` 计数、跨文件的隐式初始化顺序依赖。
5. 纯数学函数（`linalg.ts`、`alfano.ts` 的公式）保持函数式**不违反本条**：
   它们无状态、无依赖，包装成对象反而降低可测性。规则只约束**有状态**的东西。

**仍未处理**：`src/worker/screening-thread.ts` 的模块级可变缓存
（`sharedTracks`、`sources`、`parsed`）与模块级 `let` 计数（`usedBytes`、
`cachedChars`）应收敛为一个 `ThreadScratch` 类。此前这里写着"见 CHANGELOG 0.1.4"，
而该条目并不存在 —— 记为已知欠账，不假装已排期。

## 3. 工具

三维构建须先按 docs/RUST-API.md 准备 SpaceEyes 核心，验证 Wasm 时钟、真实总览与回放。根包、app、catalogue、gp、mcp、viewer 和 tools/release 的 Cargo.toml 版本保持一致，与各自的 Cargo.lock 纳入版本管理，禁止提交 target。每个版本同步 Cargo 与兼容期 npm 根版本，在七个包中分别执行 cargo fmt --check、cargo test --locked 及下述兼容检查。迁移完成后由等效 Rust 检查接管。

开发和发布前运行 `cargo run --manifest-path app/Cargo.toml --locked -- spaceenv-check`。上游新提交与正式标签均需评估。按迁移计划核对 Rust 接口、非 Rust 科学模块、输入格式与单位。网络失败表示状态未知，不能记录为已同步。只在单独验证后更新 app/Cargo.lock。

## 4. 多语言（硬性）

- 首期支持 6 种语言：`zh-CN`、`en`、`es`、`fr`、`de`、`ja`。
- 所有面向用户的文案必须来自字典，**禁止在 JSX/TSX 里写死中文或英文**。
- 新增文案必须同时补齐 6 个语种的键，缺失键由构建期检查报错（不是运行期回退）。
- 技术标识（`STARLINK-1234`、CCSDS 字段名、单位 `km/s`）不翻译。
- 时间与数字按 locale 格式化；轨道数据本身与语言无关。

## 5. 版本控制

### 5.1 版本号

- **每次迭代只递增补丁号**：`0.1.4` → `0.1.5` → …。不跳号、不并行多分支各改各的版本。
- 一次提交对应一个版本。**一个版本 = 一次提交 + 一个 tag + 一次推送**，三者缺一不算发布。

### 五大体系的阶段验收（强制）

从 v0.1.311 起，按 [低轨安全总体方案](docs/LEO-SAFETY-COORDINATION.md) 推进。每阶段在开发前确定本次涉及的体系、待验证的结论、对照方法、计量单位和通过条件。编目、轨道安全、空间环境、太空天气、太空碎片分别使用 catalogue、orbit、environment、weather、debris。跨体系变更须逐项说明，并验证同一事件或快照下的联动。未触及的体系不重复填报。

提交 `docs/acceptance/<版本号>.json`，参考 [五项基线](docs/acceptance/0.1.311.json)。version 与清单一致。stages 内每个涉及的 system 一条记录，scope 指明放行范围，limitations 列出未覆盖情况。每项均须具备下列证据。

1. **数据依据**。data 交代来源、样本选择、时间范围、版本或快照标识和缺测。仅提交有权公开的摘要。
2. **算法依据**。algorithm 交代模型、公式、适用条件和对照方法。注明时间与坐标基准，区分实测、推算与外部报告。
3. **实测结果**。reproduce 提供可复跑入口和必要输入。checks 记录实际数值 actual、指标 metric 与单位 unit。生产数据和模拟用例分别说明。
4. **验收标准**。每项数值指定 op 和 limit，支持等于 eq、不超过 le、至少 ge。边界、缺测或异常验证失败须保留原因并整改复测，禁止为通过验收事后降低标准。

候选、发布、远端复核均离线校验记录与数值。维护者还须核对范围是否完整、数据是否适用及原始测试输出。离线检查不连接操作者数据库，不证明数据真实或达到运行精度。缺乏独立真值时只能放行已验证的功能或基线。

### 编译成果保留与清理（强制）

**只保留一份最新且验证通过的编译成果。禁止按日期、版本号、测试轮次或服务实例长期堆积编译结果。编译、测试或发布结束后，立即清理本轮产生的无效临时文件。**

1. 编译前检查构建盘和临时盘空间。跨版本验收在仓库根目录运行 `cargo verify-rust`，七个包共用本轮临时目录。默认关闭增量编译及调试符号。需要调试时只在本轮命令环境中开启。
2. 同一平台的同一个程序只保留一份最新可用文件。网页、同步、监控和筛查共用同一份 CLI。MCP、Wasm 和必要的运行依赖属于同一套成果，每个必需组件各保留一份。不要为不同进程复制同一程序。
3. 新成果通过验收并完成切换后，立即移除旧版本、重复副本和无效的中间文件。验证失败时保留上一份可用成果，清理失败产物。仍被进程占用的旧文件必须记录路径和占用者，释放后立即补清。不得为了清理而中断正在写入数据的任务。
4. 成功、失败或取消任务都要检查并回收本轮临时目录、测试生成物和无效编译缓存。异常中断时在下次构建前补查。只清理已确认归属本项目且可重新生成的文件，禁止整目录删除混放其他资源的 `target`。保留源码、数据库、历史归档、凭据、许可证和必要的 SpaceEyes 资源。
5. 验收时核对保留版本、实际运行路径、临时目录是否消失和清理前后的可用空间。如有未清项，记录原因并跟进，不得把清理标为完成。

### 5.2 发布流程（照抄执行，顺序不能颠倒）

```bash
# 1) 同步七个 Cargo 包与各自的锁文件，并修改兼容版本
#    package.json 的 "version" 与 package-lock.json 的 "version"（根对象与 packages[""] 各一处）
# 2) 在 CHANGELOG.md 顶部新增 "## [X.Y.Z] - YYYY-MM-DD" 条目
#    写清"为什么改"；影响计算结果/数据格式的改动必须写验证方式
# 3) 用一次性目录完成七个 Rust 包的验收，再运行兼容检查
# 先准备 SpaceEyes 资源，参见 docs/RUST-API.md。请在仓库根目录执行。
cargo verify-rust
# 确认验收临时目录已回收，发布切换后按强制编译规则复核单份成果
npx tsc --noEmit && npm test && npm run check

# 4) 提交（首行必须形如 vX.Y.Z: 一句话摘要）
git add -A
git commit -m "vX.Y.Z: 一句话摘要"   # 正文写动机与验证

# 5) 打 tag（名字必须带 v 前缀，且等于 package.json 的版本）
git tag vX.Y.Z

# 仅候选检查允许最新一条、紧邻上一标签的补丁版本暂时无标签。
# 推送前必须在干净工作区严格校验发布版本与 HEAD。
npm run check:release

# 6) 推送：分支与 tag 都推
git push origin main
git push origin --tags

# 7) 回读确认（第 8 步会自动做，也可手工执行）
git ls-remote --tags origin | wc -l && git tag | wc -l
```

```
# 8) 发布校验：五项全过才算发布完成
cargo run --locked --release --manifest-path tools/release/Cargo.toml -- verify
```

兼容入口 `npm run release:verify` 调用同一个 Rust 工具。请在完整 Git 仓库中运行。candidate 只允许紧邻上一标签的最新补丁暂未打标签。release 要求工作区干净并核对 HEAD。verify 还检查 main 的跟踪关系并实时读取 origin，核对主分支和全部标签的对象 ID。读取失败时不能确认发布。三种模式都不推送或修改引用。

### 5.3 「四处一致」的完整定义

| # | 位置 | 要求 | 谁来查 |
|---|---|---|---|
| 1 | `package.json` | `version` = X.Y.Z | `npm run check` |
| 2 | `package-lock.json` | 根对象与 `packages[""]` 的 `version` = X.Y.Z | `npm run check` |
| 3 | `CHANGELOG.md` | 首条 = `## [X.Y.Z]` | `npm run check` |
| 4 | git tag | 存在 `vX.Y.Z`，且指向 HEAD | `npm run check:release` + `npm run release:verify` |
| 5 | **远端** | `origin` 上有该提交与该 tag | `npm run release:verify` |
| 6 | **每条历史 tag** | `git show vX.Y.Z:package.json` 的 version 与 `git show vX.Y.Z:CHANGELOG.md` 的首条都等于 X.Y.Z | `npm run check` 逐条校验全部 tag |

前四条是**本地**一致，`npm run check` 能离线查；第 5 条必须联网，只有
`npm run release:verify` 能查。**本地一致 ≠ 已发布**：曾出现 17 个提交与 17 个 tag 全部只
在本地、`npm run check` 一路绿灯的情况——这就是第 5 条存在的原因。

### 5.4 三个必须知道的坑

1. **`git push --follow-tags` 带不走本仓库的 tag。** 它只推**附注 tag**；本仓库用的
   （除 v0.1.2 与 v0.1.5 外）是**轻量 tag**，会被静默略过。必须显式 `git push origin --tags`。
2. **不要用重建 tag 的方式做测试。** 删掉再建会改变 tag 的类型（附注 ↔ 轻量），指向同一提交
   也无法推送，且历史被改动。测试未推送状态请用一次性名字（如 `v0.0.0-negative-test`）并在
   测完立刻删除。
3. **tag 打在错误的提交上，本地检查查不出。** 所以 `npm run check` 逐条读取每个 tag 自己的
   `package.json` 与 `CHANGELOG.md`，而不是只比对 HEAD 与最新 tag。

### 5.5 记录要求

- `CHANGELOG.md` 每条写清**为什么改**，而不只是"改了什么"。
- 影响计算结果、剪枝策略或数据格式的改动，必须写明验证方式。
- 已知问题单列，不藏在"修复"里。
- 提交信息首行为 `vX.Y.Z: 一句话摘要`，正文说明动机与验证。

## 6. 仓库内容

- **禁止入库**：星历缓存、SQLite 数据库、任何模型/星历下载产物、凭据、证书私钥。
- `.gitignore` 规则**必须带锚点或限定目录**。历史上裸写 `core` 曾把 `src/lib/core/`
  整个计算内核忽略掉，仓库因此无法编译——这是本条规则的由来。
- 提交前必须跑一遍「本地源文件 vs `git ls-files`」比对，确认无遗漏。

## 9. 视觉规范（spacelibre VI）

视觉规范以 **<https://vi.spacelibre.cn>**（VI 手册 1.5.34）为准，矢量母版与令牌同步自
<https://github.com/spacelibres/vi>。本仓库只是消费者，不自行解释规范：

1. **颜色只有一个来源**：`src/lib/vi/palette.ts`。CSS、SpaceEyes、SVG、图标
   一律从它读取。禁止在任何组件、样式表或场景代码里写十六进制色值——
   `npm run check` 会拦截。
2. **token 与资源由脚本生成**：`npm run vi` 生成 `src/app/vi-tokens.css` 与
   `public/vi/*.svg`。手改生成物会在下次生成时丢失。
3. **Logo 用真实矢量母版**（`design/vi-source/`，来自 VI 仓库），不得用文字或
   自绘圆环代替。单色母版（black / white / navy）保持单一墨色，任何主题变化都
   不得给它们加辅助色。全彩母版按主题重着色**星球**；蒙版的结构色 black / white
   永不参与主题化。

   **编排按用途选，不能拿上下编排硬塞进导航**（VI §编排）：

   | 用途 | 母版 | SVG 画布 | 最小显示宽度 |
   |---|---|---|---|
   | 网站导航、页脚、文档标题区 | horizontal | 810 × 180 | **≥ 240 px** |
   | 封面、启动页、品牌展示 | stacked | 620 × 430 | ≥ 180 px |
   | 头像、应用标识、紧凑空间 | icon | 256 × 256 | ≥ 48 px |

   **安全留白 = 画布高度的 25%**，四周各留出这么多。因此导航栏宽度不是审美选择：
   240 px 宽的水平母版高 53.3 px，留白 13.3 px，侧栏至少要 240 + 2 × 13.3 =
   **266.7 px** —— `--sidebar-w` 由 `tools/vi.ts` 按这个算式生成（当前 272 px）。
   低于最小尺寸时换编排（导航降到 icon 母版），不是把母版缩小。
4. **可读性优先**：正文对比度 ≥ 4.5:1，大字 ≥ 3:1。状态色（success / warning /
   danger）按白纸设计，在深色背景上须经 `legibleOn()` 提升到阈值，不得另造一套
   暗色专用色。语义色（风险等级、状态）不跟随装饰性强调色变化。
5. **切换必须覆盖整页**：导航、背景、卡片、图表、3D 画布、favicon、下载的 SVG
   都要跟随，不能只换面板。
6. **字体**：拉丁文 Arial / Arial Bold，中文用系统无衬线，技术元数据用等宽
   （Consolas）。Logo 是轮廓矢量，不是字体。
7. **轨道等装饰元素**：连续、置于内容之后、自然淡出；不得用不透明色块遮挡接缝。

## 7. 提交前必须通过的检查

```bash
npx tsc --noEmit            # 类型
npm test                    # 测试套件
npm run check               # Rust 工程规则和旧站兼容检查
```

综合命令先运行 `cargo run --locked --release --manifest-path tools/release/Cargo.toml -- candidate`，严格检查时将 candidate 改为 release。Rust 工具核对版本和历史标签、Python 脚本与调用、忽略规则、核心文件跟踪、敏感路径、索引与工作区的令牌特征，以及 Rust 网页词典和直接引用的键。

Rust 综合检查同时检查场景与网页颜色来源、六套 VI 明暗配色、CSS 变量、矢量标志与双色字标。单独检查配色与标志可运行 `cargo run --locked --release --manifest-path tools/release/Cargo.toml -- vi` 或 `npm run check:css`。

随后运行 `node --conditions=react-server --import tsx tools/check.ts`，检查旧站词典、引用、硬编码文案、组件语法树中的颜色常量和客户端构建产物。两部分均须通过。

**发布后**还要跑一次（它联远端，所以不在提交前那三条里）：

```bash
npm run release:verify   # 工作区干净 / HEAD 已打 tag / 每条 tag 自带版本 / 无未推送提交 / 远端 tag 与本地一致
```

五项全过才叫"已发布"。只跑前三条会让版本留在本地——曾经 17 个版本就这样没上到 GitHub。

## 8. 数据抓取与刷新（硬性）

这一节约束"怎么去拿数据"，不是"拿什么数据"。违反它的典型症状是**带宽与重建时间**
被浪费掉，而所有行数、所有测试看上去都正常。

1. **不变的数据不重新下载。** 每个支持 `ETag` / `Last-Modified` 的端点，抓取时必须带上
   上一轮的 validator（`if-none-match` / `if-modified-since`）；服务器回 `304` 就是
   "没有更新"，本轮传输量必须为 0，并记为 `source_fetches.status = 'unchanged'`。
   validator 由 `SourceLedger.lastValidators()` 读出、`finish()` 写回，不另存文件。
2. **"到期"不等于"要传"。** 节奏（`downloads.ts` 的 `refreshMinutes`）只决定什么时候去问；
   要不要传由 304 决定；要不要重建由"本轮是否有 `status='ok'` 的行"决定。
   没有新字节就不跑 `load → wide → classify → events`。
3. **两种状态都算"检查过了"。** 判断是否到期用 `status IN ('ok','unchanged')`。
   只认 `'ok'` 会让每个 304 之后都被判成"从未抓取"，于是每轮重抓——比不做条件请求更糟。
4. **能力范围要写清楚，不许假装全都省了。** 2026-10-30 实测：Spacebook、
   Space-Track、DISCOS **都不发** `ETag` / `Last-Modified`（且多数是
   `cache-control: no-store`），所以条件请求当前省下的是 **0 字节**。机制必须保留
   （上游或 CDN 一旦开始发就立刻生效，不发时不加条件头、行为不变），但对外**不得**
   宣称它省了带宽。查询型 API（Space-Track `/basicspacedata/query/`）没有整文件
   validator，仍按节奏整取；分页爬取（DISCOS）省的是已缓存的分页，不是整档。
   实测数据与例外全部记在 `docs/DATA-SOURCES.md`。
5. **归档层继续用 SHA-256 兜底。** 服务端不给 validator、或给了但内容其实变了，
   `archive.store()` 的同哈希判断仍然保证不写重复档——但这条曾经是假的：
   文件名只带 12 位哈希，比较却拿它去对 64 位摘要，于是每次都写新档，
   四天攒出 1 GB 重复（0.1.72 修好，`tests/archive-dedupe.test.ts` 锁住）。
   **写进注释的优化，没人断言就等于没做。**
6. **每个出口都必须显式要 gzip。** 常量在 `src/lib/net/encoding.ts`
   （`ACCEPT_ENCODING = "gzip, deflate"`），新增任何出站 HTTP 都要用它，
   包括自建的 socket 传输。不能留给运行时默认协商：undici 默认要 brotli，
   实测在 30 MB 的主体上 gzip 传 7.23 MB / 1.3 s，brotli 传 8.59 MB / 2.5 s
   ——更慢也更大。**不走 `fetch` 的路径必须自己调用 `decodeBody()`**：
   `http.request` 不解压，把压缩字节交给文本流水线会以"incomplete body"
   的形式在很久以后才炸，或者更糟——解析出一段被截断的正文。
   仓库里凡是写"约 XX MB"的地方，都是**解压后**大小，不是线路传输量。
   逐端点的实测压缩比见 `docs/DATA-SOURCES.md`：12 个端点里只有 5 个会压缩，
   **能省多少由服务端决定**，不得宣称一个客户端做不到的比例。
7. **验证方式不能只靠连上游。** `tests/http-conditional.test.ts` 起本地 `node:http`
   文件服务，断言第二次请求是 304 且**写入 socket 的主体字节为 0**。
   改这条链路却让该测试变红，就是改坏了。

## 10. 文档（/docs）

`/docs` 的结构与官方 <https://space-safety.starlink.com/docs> 逐页对齐：入门、API 参考、
教程、专题文章。**内容按本部署的真实行为写，不抄官方原文**——描述别人服务的散文
比没有更糟。

### 内容放在哪，为什么不在 src/

- 正文与结构化参考在 `content/docs/`（`nav.json`、`endpoints.json`、`pages/<locale>/*.md`）。
- **不能放 `src/`**：`npm run check` 要求 `src/` 里每一处用户可见字符串都来自词典，
  文档正文是内容不是界面文案。`src/` 里只留文档区的标题、表头这些界面词（`docs.*`）。

### 语言政策

- 正文只用 **en** 与 **zh-CN** 两种语言撰写；缺译文的语种**回退到英文并在页面上明示**
  （`docs.fallbackNotice`）。不带提示的回退，会让读者引用一篇从没为他写过的页面。
- `Localised` 的键就是 `en` / `zh-CN`。写成 `zh` 会静默取不到值——
  `tests/docs-parity.test.ts` 会拦住。

### 端点参考的规则

1. **一个端点一条记录**，含方法、路径、每个参数（位置/类型/是否必填/双语义说明）、
   请求体字段、每个状态码的字段表与示例。
2. **官方契约之外的必须标 `extension: true`**，并且分组只能是 `extension`。
3. **路由与文档必须双向一致**：文档写了的路由必须存在，路由存在的必须写进文档
   （`/api/internal/*` 与 `/api/models/*` 是机器接口，豁免）。
4. 参数要么写清取值域，要么写清为什么没有——不许留空。

`tests/docs-parity.test.ts` 与 `tests/markdown-render.test.ts` 是这两节的可执行版本：
改文档结构却让它们变红，就是改坏了。
