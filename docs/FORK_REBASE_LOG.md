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

（待填写）

### 2.3 CalDAV 任务列表核心层

（待填写）

### 2.4 CalDAV 任务列表 UI

（待填写）

### 2.5 版本与翻译

（待填写）

---

## 3. 后续合并上游的标准流程

1. `git fetch upstream --tags`，在改造分支上 `git merge --no-ff upstream/main`。
2. 按第 1 节表格逐条核对 fork 既有定制（F1–F9）。
3. 按第 2 节逐条核对本次改造点（2.2–2.5），确认未被覆盖。
4. 若上游改动了同一文件导致冲突：**保留上游的通用改进，调整 fork 改造代码适配之**；适配后在对应条目登记。
5. 跑翻译门禁等价校验（es/ru pot 变更后必须补齐）。
6. 更新本文件基线表与改造条目。
