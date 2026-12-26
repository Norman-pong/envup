---
name: Envup Release
description: 发布 envup 新版本并持续跟进到 crates.io 与 Homebrew Tap 可用。当用户要求整理提交、升级版本、跟进 CI、执行 Windows 发布回归、发布 crates.io、更新 brew formula 或恢复中断的发布流程时使用；也适用于“继续发布”“发布到 crates.io 和 brew”等请求。
metadata:
  internal: true
---

# envup 发布流程

## 1. 确认目标与授权

- 先读项目根目录 `AGENTS.md` 与 `PLAN.md`，确认目标版本、当前变更、平台缺口和发布约束。
- 提交、推送、crates.io 发布、Homebrew Tap 提交与推送分别核对用户授权；本技能自身不授予这些权限。
- Windows 真实回归只使用获授权的隔离环境、临时配置目录和专用测试键。不得使用真实 `Path`、用户秘密、启动文件或已有受管键做试验。
- 同一环境以前完成过验收时，先查 `PLAN.md`、Lore、既有发布脚本和相关历史会话，恢复已证明可行的运行方式。历史证据不足前，不盲目更换目录，也不把放宽门禁作为首选解决方案。
- 保护已有工作。若工作区或 Tap 存在无关改动，先隔离或停止相关步骤，不覆盖、不回退。

## 2. 整理与本地门禁

1. 按本机 Lore 适配器查询所有待改路径的 `constraints`、`rejected`、`directives`。
2. 按 SemVer 选择版本，更新 `Cargo.toml` 与本包 `Cargo.lock` 版本，不夹带依赖升级。
3. 复核最终差异、敏感信息、测试隔离和文档声明，运行：

   ```bash
   cargo fmt --check
   cargo clippy --all-targets --locked -- -D warnings
   cargo test --all-targets --locked
   cargo build --release --locked
   cargo package --locked --allow-dirty
   git diff --check
   ```

4. 区分实际执行、条件跳过和未运行。`cargo test` 的总通过数只证明没有失败，不证明平台专项测试真的执行；本机没有 `pwsh` 时，逐项检查 PowerShell 测试日志，直接 `return` 的用例记为跳过，不得写成真实 PowerShell 通过。CI 可以补足平台覆盖，但不能替代 Windows 真实注册表回归。
5. 新增回归应先证明会针对原缺陷失败，再证明修复后通过。无法执行的平台测试必须明确记为缺口，不能把条件跳过写成真实平台通过。
6. 使用 Conventional Commits 与 `lore commit` 提交。记录关键取舍、实际验证和未验证范围；未获提交授权时不要暂存。

## 3. 推送并持续跟进 CI

1. 推送前获取远端并确认不会覆盖他人提交，然后推送目标分支。
2. 用提交 SHA 找到唯一对应的 CI run：

   ```bash
   gh run list --commit <commit-sha> --json databaseId,status,conclusion,url
   gh run watch <run-id> --exit-status --interval 10
   ```

3. 后台 watch 的超时必须覆盖排队和最长 job。watch 被杀掉不代表 CI 已结束；超时后重新跟进同一 run，不靠 sleep 或反复查询代替事件通知。长 CI 等待期间只处理不依赖结果的准备工作。
4. 用 `gh run view <run-id> --json status,conclusion,headSha,jobs` 核实 `status=completed`、`conclusion=success`、`headSha` 与候选提交一致，且三平台 matrix 全部成功。仍有 job 运行时不下最终结论；失败时读取具体 job 日志并修复，再从本地门禁与提交步骤继续，不得发布失败或缺失产物的版本。
5. 从同一 run 下载 `envup-windows-x86_64`，记录 run URL、提交 SHA、artifact SHA-256 和本地产物路径，确保真实回归与 CI 验收的是同一源码。

## 4. Windows PowerShell 5.1 发布回归

- 在获授权的 Windows 隔离环境执行，优先复用既定 `WindowsTest1787`。开始新回归前，先恢复该环境上次成功的启动器、路径形式和清理方法；平台错误出现时，优先做能区分候选原因的最小探针，不连续尝试没有新信息的目录或调用形式。
- 使用 `ENVUP_CONFIG_DIR` 指向临时目录，通过 `init powershell` 在当前进程加载集成；不要运行 `setup`，不要写 PowerShell profile。复杂命令使用 `-EncodedCommand` 避免 SSH 与 PowerShell 双层展开，脚本执行策略只能对本次进程设置，不能修改系统策略。
- 上传后、任何注册表写入前，核对远端 exe 的 SHA-256 与同一 CI artifact 一致，并核对 `--version`。脚本先做语法解析和预检，再进入可能产生副作用的阶段。
- 只使用 `ENVUP_CASE_PROBE`、`ENVUP_NOTE_PROBE` 等专用测试键。逐个预检注册表与当前进程；用独立的 `ownsProbes` 状态标记本轮已取得测试键所有权，它只能在全部预检通过后启用。若键原本存在，拒绝测试且清理阶段不得删除原值。
- 至少验证：
  - 大小写拼写变更后的 TOML replace + sync，注册表与当前 PowerShell 都保留新值，不出现别名删除。
  - `--note=`、`--note=TEXT`、独立备注、空值附带备注，变量值不被误改。
  - TOML 导出导入、脱敏错误、设置、删除及重复 sync 的关键路径。
- 若 SSH PowerShell 的 `&` 原生启动在 ShellExecute 阶段被策略拒绝，不修改或关闭安全策略。直接 CLI 可用 `.NET ProcessStartInfo` 且 `UseShellExecute=$false`；需要同时覆盖真实包装函数时，可在临时目录用只转发参数和 stdin 的 `envup.cmd` 启动同一 CI exe，不能使用 mock 或替代实现。记录该进程启动适配，不能把它写成桌面交互 ShellExecute 已验收；仍无法运行则停止发布。
- Windows PowerShell 5.1 在 `ErrorActionPreference=Stop` 下，预期失败命令的 stderr 重定向可能提前抛出 `NativeCommandError`。将预期失败调用局部切到 `Continue`，立即保存退出码并恢复 `Stop`，错误码、错误内容和脱敏断言仍必须全部执行。
- 用 `try/finally` 删除本轮测试键和临时目录，并在外层清理上传目录；从注册表、当前进程和文件系统确认无残留。清理失败必须作为回归失败报告，不能因主测试通过而掩盖。
- CI 或真实回归未通过时停止 crates.io 与 Tap 发布。记录 run、artifact、PowerShell 版本、实际覆盖、启动适配和剩余缺口。

## 5. 发布 crates.io

1. 确认目标版本尚未存在，先执行：

   ```bash
   cargo publish --registry crates-io --locked --dry-run
   ```

2. 在干净工作区发布实际通过上述验收的同一提交：

   ```bash
   cargo publish --registry crates-io --locked
   ```

3. 用带明确 User-Agent 的 crates.io API 核对版本、`yanked=false` 和 checksum；从 `https://static.crates.io/crates/envup/envup-<version>.crate` 下载官方源包，确认本地 SHA-256 与 API 完全一致。
4. 使用独立且全新的 `CARGO_HOME` 与安装 root 做官方索引全新安装：

   ```bash
   install_root="$(mktemp -d "${TMPDIR:-/tmp}/envup-install.XXXXXX")"
   CARGO_HOME="$install_root/cargo-home" cargo install envup --version <version> --locked --registry crates-io --root "$install_root/root"
   ```

   仅传 `--registry crates-io` 不会消除开发机的 source replacement。日志必须显示官方 `crates.io index`，不得把 `rsproxy-sparse` 等镜像下载记为官方索引验收。核对 `--version` 和本轮新增命令帮助后清理临时目录。
5. 发布失败时不得继续 Tap。版本已发布后不可覆盖；需要变更时发布新版本，不自行 yank。

## 6. 发布 Homebrew Tap

1. 阅读 Tap 的 `AGENTS.md`，确认工作区干净并遵守其 Lore 与提交约定。
2. 从 `https://static.crates.io/crates/envup/envup-<version>.crate` 下载官方源包并计算 SHA-256。不得使用本地打包文件或镜像值代替。
3. 同步更新 `Formula/envup.rb` 的 URL、SHA-256 和 Tap README 版本表。
4. 在 Tap 根目录运行：

   ```bash
   ./script/verify
   brew livecheck norman-pong/tap/envup
   ```

5. 使用 Homebrew 公式习惯提交，例如 `envup 0.4.0`，经授权后推送。
6. 远端推送后执行 `brew update`，核对 Tap 本地与远端均为刚推送的提交，再运行：

   ```bash
   brew install --build-from-source norman-pong/tap/envup
   brew test norman-pong/tap/envup
   envup --version
   ```

   `already installed`、`up-to-date` 或复用本地 formula 的构建都不算远端安装验收。若同版本已经安装，在获授权的本机验收环境先 `brew uninstall envup` 移除 Homebrew 包，再执行上述安装，或使用等价隔离 Homebrew；这不是运行 `envup uninstall`，不得触碰用户 envup 配置。
7. formula 测试必须隔离 `ENVUP_CONFIG_DIR`，不得启动服务或修改真实环境变量配置。

## 7. 收尾与恢复

- 核实 crates.io 官方索引、静态 crate 的 SHA-256、Tap 远端提交和实际安装命令版本，再更新 `PLAN.md`；不得提前写“已发布”。
- 若更新 `PLAN.md` 或发布技能本身，按项目约定单独验证和提交，不把后续状态提交混入已发布源码。
- 最终报告版本、源码提交、CI run、Windows 回归、crates.io、Tap 提交和实际安装结果，以及仍存在的验证缺口。
- 若过程中出现门禁误判、重复失败或用户纠正，先定位是检查缺失、未执行还是证据读取错误，再把稳定且限于本项目的改进合并到对应步骤。记录适用边界，不用一次性环境故障扩张流程；更新后尽量用独立会话复测原场景和相邻场景，无行为对照时只报静态改进。
- 若 crates.io 已发布而 Tap 失败，明确报告部分完成状态并保留可重试差异；不得假报全部成功，也不得用覆盖已发布 crate 的方式回滚。
