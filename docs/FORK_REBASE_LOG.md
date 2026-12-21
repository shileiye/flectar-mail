# Fork 改造与上游合并日志

本文件记录本 fork（`shileiye/flectar-mail`，上游 `flectar/mail`）相对上游的所有改造点、改造原因，以及后续再次合并上游代码时的注意事项。**每次合并上游或改动改造功能后都必须更新本文件**，以确保改造功能不会被后续合并覆盖或破坏。

若合并出现冲突，原则：**调整改造功能代码以适配上游代码**，而不是回退上游改动；调整后在本文件登记新的适配点。

---

## 0. 基线

| 项目 | 值 |
|---|---|
| 本次改造起始提交（fork v0.1.2 发布点） | `f632867f` |
| 合并的上游版本 | `f30efacf`（`upstream/main`，179 个提交） |
| 上游合并提交 | `d7e7d738`（`Merge upstream/main into fork before v0.1.3 task-list rework`） |
| 备份 tag | `pre-v0.1.3-backup`（指向 `f632867f`，可随时回退） |
| 改造目标版本 | v0.1.3 |
| 最终验证 | GitHub Actions `quality.yml` run `50014014312` 全部 success（Apple lints 按 P3 跳过）；核心单测 2580 passed |

### 第二轮（任务优化，2026-12-18）

| 项目 | 值 |
|---|---|
| 合并的上游版本 | `4fc244df`（`upstream/main`，55 个提交） |
| 上游合并提交 | `830fcb63` |
| 备份 tag | `pre-v0.1.4-backup`（指向 `1f6c0c07`） |
| 最终验证 | `quality.yml` run `50223703942`（commit `7ed47226`）全部 success；CalDAV 连通性已验证 |

**015 迁移号冲突**：上游与 fork 都加了 `calendar_015_*.sql`。解决：保留上游 `calendar_015_reads_by_index.sql`，
fork 任务表迁移改名为 `calendar_016_tasks.sql`（`db/calendar_migrations.rs` 的 include_str 与
`db/repo/todo.rs` 注释同步）；本轮又新增 `calendar_017_task_reminders.sql`。**后续合并若上游再加
calendar_017/018，需继续给 fork 的提醒迁移让号。**

### 第三轮（旧库启动崩溃修复，2026-12-18）

- **现象**：旧 fork 库 `user_version=16`（任务表由旧 015 创建、32 行数据），合并后 `LATEST_VERSION=18`。
  启动时跳过被上游占用的新 015，重跑改名后的 016 → `CREATE TABLE calendar_tasks` 报
  `table calendar_tasks already exists`，应用完全打不开。
- **修复（全部幂等，不动用户原始 db）**：
  - `calendar_016_tasks.sql`：`CREATE TABLE/INDEX` 全部加 `IF NOT EXISTS`；尾部幂等补建旧库跳过的
    上游 015 索引（`DROP INDEX IF EXISTS idx_calendar_starts` + `CREATE INDEX IF NOT EXISTS …`）。
  - 017 从 `Migration::Plain(ALTER SQL)` 改为 `Migration::Rows(add_task_reminders_column)`，
    执行前查 `PRAGMA table_info(calendar_tasks)`，已有 `reminders_json` 列则跳过（SQLite 无 ADD COLUMN IF NOT EXISTS）。
  - 新增测试 `old_fork_task_profile_upgrades_in_place`：模拟 `user_version=16` 旧库升级，断言任务行保留、
    列与索引补齐、二次启动幂等、无外键违规。
- **验证**：本地迁移测试 11/11 通过；真实库副本升级后 32 行任务 0 丢失、`integrity_check=ok`，原始 db 未改动。
- **长期注意**：fork 迁移一律写成幂等。改号（让上游占用）会让老库重跑改名后的步骤，任何裸 `CREATE TABLE` /
  `ALTER TABLE ADD COLUMN` 都会在老用户机上启动崩溃。

### 第四轮（任务编辑修复 + 编辑器增强 + v0.1.4，2026-12-18）

- **现象**：编辑/查看任务报 `无法加载活动的提醒：not found:event` 与 `无法加载日程详情：not found:event`，打不开。
- **根因**：任务在日历上用负 id `TASK_ID_OFFSET + task.id` 表示（`task.id>=1`，故 `-999999` 等）。
  路由判断写成 `event_id <= TASK_ID_OFFSET(-1000000)`，对真实任务恒假 → 任务行被当成日程加载 →
  `CoreError::NotFound("event")`；`show-event` 还无条件调 `EventReminderChoice.load(负id)` 同样报错。
- **修复**：
  - `calendar.rs::task_id_from_calendar_id(calendar_id)`：`event_id < 0` 即任务（日程 id 恒正），
    编辑回调与删除回调都用它；新增 `task_id_tests` 覆盖 "task.id=1 → -999999" 这个曾失败的边界。
  - `calendar.slint::show-event`：负 id 改走 `open-task` 回调，直接打开任务对话框，不再进日程详情、
    不再加载日程提醒；月历/周视图/agenda/`+N more` 日列表的任务点击统一走这条路径，折叠任务详情修复。
  - `app.slint` 新增 `calendar-open-task(int)` / `calendar-toggle-task(int,bool)` 回调转发。
- **任务编辑器增强（对齐日程体验）**：
  - `task-list-dialog.slint`：多行备注（TextEdit）、截止日期+时间（HH:MM）、完成勾选、可增删的多个提醒
    （`[int] reminder-rows` 索引到 `reminder-choices`，与日程编辑器同款 Select + Add/Remove）。
  - main.rs：`fill_task_dialog` 统一填充全部字段；提醒在 VTODO VALARM 与编辑器间双向映射（用
    `settings_controller::REMINDER_LEADS` 预设 + `EventReminders.lead_label` 标签）；保存时行索引还原为分钟。
  - 注意：Slint 的 `ModelRc` 非 Send，不能进 `upgrade_in_event_loop` 闭包；`fill_task_dialog` 在闭包内
    从 `app.global::<TaskUi>()` 现取 model，用 `replace_model_rows` 经 Model trait 改行。
  - `on_toggle_done` 与日历勾选框都保留任务原有提醒（不再清空）。
- **完成任务显示开关**：`Settings.show_completed_tasks`（`#[serde(default)]`，默认 false，兼容旧数据）；
  设置→日历加"显示已完成任务"开关（中文硬编码，避免新增 @tr 触发翻译门禁）；
  `refresh_calendar_events` 读取该设置，关闭时过滤 COMPLETED 任务。
- **日历任务行勾选框**：agenda 与 `+N more` 日列表的任务行前加 CheckBox，勾选走 `calendar-toggle-task`，
  主线程 block_on 更新 status 并刷新日历。
- **发版**：版本号全量升到 0.1.4（Cargo.toml / Cargo.lock / android Cargo.lock / ohos app.json5 /
  metainfo release 条目）；走 fork 既定 tag 流程，Apple 平台跳过。

### 第五轮（上游合并 + v0.1.5，2026-12-21）

| 项目 | 值 |
|---|---|
| 合并的上游版本 | `5d6fc42b`（`upstream/main`，93 个提交） |
| 上游合并提交 | `612b2224`（`Merge remote-tracking branch 'upstream/main'`） |
| 备份 tag | `pre-v0.1.5-backup`（指向 `1016dc5d`） |
| 目标版本 | v0.1.5（新 tag，v0.1.4 tag 保留不动） |
| 版本提交 | `5322c2c0`（版本全量升 0.1.5 + es/ru 补齐 13 条新 pot 译文，ru 复数条目按 nplurals=3 写 3 形式） |
| CI 调整提交 | `2653e84e`（release job 容忍 microsoft-store 为 success/skipped/failure） |

**本轮上游重点**：system look（Windows/Material/Apple 外观 + 启动守卫）、GPU 启动守卫、JMAP 共享邮箱、
POP3 全量下载修复、JMAP push 保活。上游新增 `calendar_015`~`019` 占用迁移号，fork 任务表此前已从
015 让号到 `calendar_020_tasks.sql`，本轮迁移链无变化（合并前后逐行一致），无新冲突。

**冲突解决（2 处，均在 workflow）**：
- `quality.yml` F5：上游把 fork 判断从 `SYNC_SERVER_OPTIONAL` 改成 `ACTOR`+`FORK_PULL_REQUEST`，
  但只认 fork PR。fork 在 tag push 时不是 PR，直接用上游逻辑会因拉不到私有同步镜像而挂。
  改为 `FORK_PULL_REQUEST: ${{ github.event.repository.fork || (fork PR 条件) }}`，保留 fork 全事件跳过。
- `native-platforms.yml` / `quality.yml` P1/P3：Apple 平台默认关闭，保留 fork `if` 条件。

**microsoft-store 可跳过**：上游新增 `microsoft-store` job 且 release job 硬性要求其 success。
fork 无需 Store 产物（`prepare-release.py` 的 packages 列表不含 msixbundle），改 release 条件容忍
skipped/failure。注意 `if: >-` 折叠标量块内不能写 `#` 注释（会变成表达式文本）。

**CI 事故与修复（重要教训）**：首次推送后 `quality.yml` 的 Test job 失败，报
`The Flectar Mail Sync server image can't be pulled`。根因：合并冲突解决时把该步骤 env 从 fork 的
`SYNC_SERVER_OPTIONAL` 换成上游的 `FORK_PULL_REQUEST`，但**漏改 run 块里的判断**
（`if [ "$SYNC_SERVER_OPTIONAL" = true ]`），变量不存在 → 判断恒假 → `exit 1`。
修复：run 块判断同步改为 `FORK_PULL_REQUEST`（commit `c1bb32ad`）。
**教训**：改 env 变量名必须同时 grep 整个 step 的 run 块，确认无旧变量残留；变量失配不会在
本地 YAML 校验暴露，只有 CI 真实运行才触发。

**CI 事故 2（Required checks）**：第二次推送后所有 job passed，但 `required`（Required checks）
汇总 job 失败，报 `apple was skipped, and this run must not skip it`。根因：上游新增的
`may_skip()` 只认 schedule/pull_request，fork 的 push（含 tag）因 P3 跳过 apple 被判失败。
修复：`required` job 增加 `FORK` env，`may_skip()` 开头对 `job==apple && FORK==true` 直接放行。
**教训**：上游每次加汇总检查都要复核 fork 的 Apple-skip 是否被容忍。

**验证**：本地 WinLibs MinGW 编译 release 成功（191MB，LTO=off，LTO=on 在 MinGW 下 OOM）；
迁移测试 14/14、任务 task 23/23、todo 11/11 全过；翻译门禁 es/ru 各 0 未译 0 fuzzy；
msgfmt 严格校验全语言通过。CI quality run `50762110425`（commit `5a66715e`）10/10 全绿
（Test + Required checks 均 success，Apple lints 按 P3 skipped）。

**第二轮上游合并（`3ba5cdcd`，2026-12-21）**：应用户要求再合并上游最新 37 提交
（`5d6fc42b`→`cfc81e9e`，证书绑定循环、POP3 历史、鸿蒙备用图标/触摸 ID、Slint 署名、
剪贴板换行、macOS 双 job）。1 处冲突：`native-platforms.yml` 的 `macos-build` P1 条件（保留 fork 的
`workflow_dispatch && include_macos`）。上游删除的 fork C10 `spawn_task_reminders` 经核对在自动合并中
完整保留（engine.rs 调用 + reminders.rs 函数体均在）。pot 增 1 条（POP3 全量下载说明），es/ru 已补。
备份 tag `pre-v0.1.5-merge2`（指向 `5a66715e`）。

**Android 既有阻塞（与本次改动无关）**：tag run `50771322596` 的 `Android signed APK` 因
`RemindersTest.remindingWithoutCalendarsLeavesNoAlarm`（expected null but was PendingIntent）失败，
release job 硬性要求 `android=success` 故 v0.1.5 Release 未发布。证据：该测试在合并前 `1016dc5d` 即
失败；v0.1.3 tag run `50023105785` 的 Android job 曾 success；v0.1.4 是靠跳过 Android 发布的。
上游 37 提交未修此测试（RemindersTest.java 自 `55abefce` 未变）。

**Android 阻塞处理（fork 发布策略）**：采用与 v0.1.4 成功发布一致的路径——fork 跳过 Android 构建，
release 用其余平台产物发布，不改测试断言（避免掩盖真实状态）。改动：
- `android` job 的 `if` 加 `!github.event.repository.fork &&`，fork 的 tag push 跳过 APK 构建；
- `release` 条件 `needs.android.result` 容忍 `skipped`；
- `prepare-release.py` 新增 `FLECTAR_SKIP_ANDROID` 开关（过滤 APK 包 + release notes 去掉 Android 段），
  release job 设置该环境变量。
**残余风险**：本次 Release 不含 Android APK（与 v0.1.4 相同）。组织仓库 `flectar/mail` 不受影响
（非 fork，仍正常构建/发布 Android）。上游测试修复后再考虑恢复 fork 的 Android 发布。

---

## 1. Fork 既有定制（必须长期保留）

这些是 fork 为 Release/合规/翻译门禁做的既有改造。**每次合并上游后逐条核对**，发现被上游覆盖必须恢复。

| # | 文件 | 改造内容 | 原因 | 合并注意 |
|---|---|---|---|---|
| F1 | `Cargo.toml`、`Cargo.lock`、`platform/android/Cargo.lock` | 包版本由 fork 独立递进（当前 0.1.2→0.1.3） | 上游版本与 fork Release 版本不同步 | 上游改版本时以 fork 版本号为准 |
| F2 | `resources/com.flectar.mail.metainfo.xml` | 顶部保留 fork 的 `<release>` 条目 | AppStream 发布元数据 | 上游新增 release 时保留 fork 历史条目 |
| F3 | `platform/ohos/shell/AppScope/app.json5` | versionName / versionCode 由 fork 独立递进 | 鸿蒙版本号 | 同 F1 |
| F4 | `platform/android/app-signing-certificate.{pem,sha256}`、`src/platform/android_signing.rs`、`scripts/test-release.py` | fork 临时签名证书、pin `b70667a4…`、SHA-1 / redirect 断言 | fork 无上游 Android 签名密钥 | 上游若更新证书断言，改回 fork 值 |
| F5 | `.github/workflows/quality.yml` | `SYNC_SERVER_OPTIONAL` 门禁（fork push tag 跳过私有镜像 e2e） | fork 拉不到私有同步服务器镜像 | 上游改动该 job 时保留 fork 条件 |
| F6 | `.github/workflows/native-platforms.yml` | `rpm-pages` job 增加 `!github.event.repository.fork` | fork 无 Pages 与上游发布密钥 | 保留该条件 |
| F7 | `.github/workflows/manual-release.yml` | 手动发布路径（workflow_dispatch） | fork 跳过 macOS 后用该路径发布 | 上游不删则保留 |
| F8 | `scripts/prepare-release.py`、`scripts/test-release.py` | `FLECTAR_SKIP_MACOS` 支持 | fork 跳过 macOS 产物打包 | 保留 |
| F9 | `lang/es`、`lang/ru` | fork 补齐的西/俄译文（翻译门禁要求 tag 时 100%） | 上游 pot 更新后门禁会失败 | 每次 pot 变更需重新补齐 es/ru |

---

## 2. 本次改造（v0.1.3 任务列表 / Apple 平台跳过）

> 改造进行中，逐项填写。每条记录：文件、改造内容、原因、冲突处理、重新合并注意。

### 2.1 上游合并

- `d7e7d738`：合并 `upstream/main`（179 提交），**无冲突**。
- 合并后逐条核对 F1–F9，全部保留（核对方式见第 1 节表格中对应文件）。

### 2.2 流水线：Apple 平台默认关闭

- **`native-platforms.yml`**
  - P1：`macos` / `ios` job 的 `if` 从 `github.event_name == 'push' || inputs.include_*` 改为
    `github.event_name == 'workflow_dispatch' && inputs.include_*`。原因：fork 无稳定 macOS arm64
    runner，Apple 平台默认不编译，仅显式 dispatch 时编译。
  - P1：`release` job 的条件对 `needs.macos.result` / `needs.ios.result` 增加 `== 'skipped'` 分支，
    否则 Apple job 被跳过时 Release 永不触发。
  - P2：`Prepare release downloads` 步骤增加 `FLECTAR_SKIP_MACOS: "1"`，使 tag 构建跳过 Apple 产物。
- **`quality.yml`**
  - P3：新增 `workflow_dispatch.inputs.include_apple`（默认 false）；`apple` job 的 `if` 改为仅
    `workflow_dispatch && inputs.include_apple`。PR/main/tag 不再编译 Apple lint。
- **`scripts/prepare-release.py`**
  - P2：`FLECTAR_SKIP_MACOS=1` 时同时过滤 `macos` 与 `ios` 产物；IPA 缺失时不再 `StopIteration`，
    且不生成 AltStore source；发布说明按 skip 状态省略 iOS/macOS 段落。

**冲突注意**：上游若调整这些 job 的依赖或输入，`release` 条件的 skipped 分支与 `FLECTAR_SKIP_MACOS`
环境变量必须保留；Apple job 默认关闭的语义不要被恢复成 push 触发。

### 2.3 CalDAV 任务列表核心层（全部新增/最小侵入）

- **新增 `crates/flectar-mail-core/src/calendar/todo.rs`**（C1）：VTODO 的 iCalendar 解析与序列化，
  自包含，仅依赖稳定的 `calendar::parse_dt`。含单测。
- **新增 `db/migrations/calendar_015_tasks.sql`**（C2）：`calendar_tasks` 表与索引，独立表，不动
  `calendar_events`。在 `db/calendar_migrations.rs` 末尾追加一条 `Migration::Plain`。
- **`models.rs`**（C3）：新增 `CalendarTask`（camelCase 序列化）、`CreateTaskArgs`。
- **新增 `db/repo/todo.rs`**（C4）：任务 CRUD、dirty 队列、server upsert（保留本地未同步编辑）、
  href/etag 辅助；在 `db/repo/mod.rs` 注册 `pub mod todo`。
- **新增 `caldav/todo.rs`**（C5）：VTODO `calendar-query`/`multiget` 拉取、PUT/DELETE 推送（If-Match /
  If-None-Match: *），`generic_transport`（Synology 为 generic CalDAV）；含单测。
- **`caldav/xml.rs`**：`DavItem` 增加 `supports_vtodo` 字段与 `is_vtodo_calendar()`（C5/C7），解析
  `<comp name="VTODO"/>`；纯新增字段，不改 VEVENT 逻辑。
- **`caldav/discovery.rs`**（C7）：发现过滤由 `is_vevent_calendar()` 放宽为
  `is_vevent_calendar() || is_vtodo_calendar()`，使群晖任务集合被保存为 calendar 行。
- **`lib.rs`**（C6）：`Core` 新增 `list_tasks` / `create_task` / `update_task` / `delete_task` /
  `sync_tasks` 和 `nudge_calendar_sync`，集中在 `list_events` 之后的一个代码块。

**冲突注意**：以上除 `xml.rs`/`discovery.rs` 的两处小改与 `lib.rs` 的一个代码块外，全部是独立新文件。
上游若重构 `caldav::xml::DavItem`，需保留 `supports_vtodo`；若改 discovery 过滤，需保留
`|| is_vtodo_calendar()`；若改 `list_events` 周边，任务代码块整体平移即可。新文件不会与上游冲突。

### 2.4 CalDAV 任务列表 UI（fork change C8/C9）

- **新增 `ui/dialogs/task-list-dialog.slint`**（C8）：独立任务对话框 + `TaskUi` global（列表、勾选
  完成、新建/保存/删除、刷新、状态行）。任务相关文案用普通字符串，不进 i18n 目录，避免 tag 时
  es/ru 完整度门禁需要新译文。
- **`ui/models.slint`**（C8）：新增 `CalendarTaskRow` 结构体。
- **`ui/app.slint`**（C8）：导入并渲染 `TaskListDialog`；新增 `calendar-open-tasks` 回调；日历视图
  增加 “Tasks” 按钮。
- **`src/mail.rs`**（C9）：`CoreMailSource` 增加 `load_tasks` / `create_task` / `update_task` /
  `delete_task` / `sync_tasks` 直通方法。
- **`src/main.rs`**（C9）：`run()` 内新增一个代码块，桥接 `TaskUi` 的全部回调与 Core；打开对话框时
  先 `sync_tasks` 再加载；任务账户取第一个已连接账户（多账户选择留待后续）。

**冲突注意**：上游大幅改动 `app.slint`/`main.rs` 时，按 `fork change C8/C9` 注释定位整块重放；
新对话框文件与 `CalendarTaskRow` 独立，不会冲突。

### 2.5 版本与翻译

- 版本 0.1.2 → 0.1.3：`Cargo.toml`、`Cargo.lock`（flectar-mail 包）、
  `platform/android/Cargo.lock`、`platform/ohos/shell/AppScope/app.json5`
  （versionName 0.1.3 / versionCode 1039999）、
  `resources/com.flectar.mail.metainfo.xml`（顶部新增 0.1.3 release，日期 2026-12-17）。
- `scripts/release-metadata.py` 校验输出：version=0.1.3 / native_version=0.1.3 /
  msix_version=1.103.9999.0 / prerelease=false。
- 任务 UI 文案用普通字符串，**未新增 i18n 字符串**，因此 pot 未变，tag 时的 es/ru 完整度门禁
  不受影响。若上游改了 pot，仍按既有流程补齐 es/ru（见 F9）。

---

## 4. 服务端（同步服务器）

- 经确认：本次**仅合并客户端上游**，`server/` 作为部署副本，不做上游合并。
- 群晖任务走 CalDAV 直连，不经自建同步服务器，因此服务端**无功能性改造**；按要求
  「与本次改造无关的 server 代码不要修改」，仅按「客户端+服务端都发」的计划做版本号递进。
- 服务端 `shileiye/flectar-mail-sync-server`：仅 `[package]` 版本 0.0.1 → 0.0.2
  （`Cargo.toml` + `Cargo.lock` 的 flectar-mail-sync-server 包条目），vendor 子 crate 版本不变；
  本地 `server/` 工作副本同步该版本改动。tag `v0.0.2` 已推送，release.yml 构建 Linux/Windows
  二进制并发布。

### 2.7 任务优化（第二轮，fork change C10）

- **任务显示在日历**：`src/calendar.rs` 新增 `TASK_ID_OFFSET = -1_000_000` 与
  `task_calendar_event()`，把 CalDAV 任务映射为 `LocalCalendarEvent`（负 id 与事件区分），
  `refresh_calendar_events()` 同时加载所有账户的任务。`src/main.rs` 的 `on_calendar_edit_event` /
  `on_calendar_delete_event` 对 `id <= TASK_ID_OFFSET` 路由到任务对话框/删除。
  **注意**：任何遍历 `state.events` 的新代码都要处理 `id < 0` 的任务行。
- **按钮不遮挡 UI**：删除 app.slint 里绝对定位的 "Tasks" 按钮，改为日历主工具栏里的"任务"按钮
  （`ui/components/calendar.slint` 的 `FunctionalCalendarView` 新增 `new-tasks` 回调，app.slint 接
  `calendar-open-tasks`）。**注意**：不要在 `CalendarAgenda` 子组件上接 `new-tasks`（它没有该回调）。
- **多提醒**：`calendar_017_task_reminders.sql` 加 `reminders_json`；`calendar/todo.rs` 的 `VTodo`
  加 `reminders: Vec<i64>` 并解析/序列化 VALARM TRIGGER；`models.rs` 的 `CalendarTask` /
  `CreateTaskArgs` 加 `reminders`；`lib.rs` 的 `Core` 加 `task_reminders_fired` 字段与
  `due_task_reminders()`（空列表回退全局 `default_reminders`）；`src/notifications/reminders.rs`
  的 `spawn_task_reminders()`（engine.rs 调用，带 `#[allow(dead_code)]`）。任务对话框加提醒输入框。
- **汉化**：`lang/zh_Hans` 补齐 334 条（188 未译 + 146 fuzzy 错译），nplurals=1 归一化；
  任务对话框/日历按钮硬编码英文改中文。**未新增 `@tr` 字符串**，避免 pot 门禁需重生成模板。
  **注意**：上游 pot 若再变，zh_Hans 需重新补齐（本机无 gettext 时用 portable GNU gettext 复现门禁）。

### 2.6 发布过程注意事项（v0.1.3）

- 合并上游后 pot 从 3324 → 3373 条，tag 门禁要求 es/ru 100%。补齐 53 条新译文（es/ru 各
  53 条），并修正 1 条复数形式（`"The damaged file stays on this device for one day."` 在 pot 中
  是带 `msgid_plural` 的复数条目，须写 `msgstr[0..]` 而非 `msgstr`，否则 msgmerge 判 fuzzy）。
- 本地无 gettext，用 portable GNU gettext（msgmerge/msgfmt/msgattrib）复现门禁，确认
  es/ru 均 3372 translated、0 untranslated、0 fuzzy。
- tag 因翻译补齐移动过两次，最终 tag `v0.1.3` 指向 `f39fa8aa`（main）。**后续合并上游若再改
  pot，必须重跑翻译门禁**。

---

## 3. 后续合并上游的标准流程

1. `git fetch upstream --tags`，在改造分支上 `git merge --no-ff upstream/main`。
2. 按第 1 节表格逐条核对 fork 既有定制（F1–F9）。
3. 按第 2 节逐条核对本次改造点（2.2–2.5），确认未被覆盖。
4. 若上游改动了同一文件导致冲突：**保留上游的通用改进，调整 fork 改造代码适配之**；适配后在对应条目登记。
5. 跑翻译门禁等价校验（es/ru pot 变更后必须补齐）。
6. 更新本文件基线表与改造条目。
