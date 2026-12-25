---
name: Envup Release
description: 发布 envup 新版本并持续跟进到 crates.io 与 Homebrew Tap 可用。当用户要求整理提交、升级版本、跟进 CI、执行 Windows 发布回归、发布 crates.io、更新 brew formula 或恢复中断的发布流程时使用；也适用于“继续发布”“发布到 crates.io 和 brew”等请求。
---

# envup 发布流程

## 1. 确认目标与授权

- 先读项目根目录 `AGENTS.md` 与 `PLAN.md`，确认目标版本、当前变更、平台缺口和发布约束。
- 提交、推送、crates.io 发布、Homebrew Tap 提交与推送分别核对用户授权；本技能自身不授予这些权限。
- Windows 真实回归只使用获授权的隔离环境、临时配置目录和专用测试键。不得使用真实 `Path`、用户秘密、启动文件或已有受管键做试验。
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

4. 新增回归应先证明会针对原缺陷失败，再证明修复后通过。无法执行的平台测试必须明确记为缺口，不能把条件跳过写成真实平台通过。
5. 使用 Conventional Commits 与 `lore commit` 提交。记录关键取舍、实际验证和未验证范围；未获提交授权时不要暂存。

## 3. 推送并持续跟进 CI

1. 推送前获取远端并确认不会覆盖他人提交，然后推送目标分支。
2. 用提交 SHA 找到唯一对应的 CI run：

   ```bash
   gh run list --commit <commit-sha> --json databaseId,status,conclusion,url
   gh run watch <run-id> --exit-status
   ```

3. 长 CI 可在后台 watch，同时处理不依赖 CI 的准备工作；不要通过 sleep 或反复轮询代替事件跟进。
4. 三平台 matrix 必须全部成功。失败时先定位并修复，再从本地门禁与提交步骤继续；不得发布失败或缺失产物的版本。
5. 从同一 run 下载 `envup-windows-x86_64`，记录 run URL、SHA 和产物路径，确保真实回归与 CI 验收的是同一源码。

## 4. Windows PowerShell 5.1 发布回归

- 在获授权的 Windows 隔离环境执行，优先复用既定 `WindowsTest1787`。
- 使用 `ENVUP_CONFIG_DIR` 指向临时目录，通过 `init powershell` 在当前进程加载集成；不要运行 `setup`，不要写 PowerShell profile。
- 只使用 `ENVUP_CASE_PROBE`、`ENVUP_NOTE_PROBE` 等专用测试键。
- 至少验证：
  - 大小写拼写变更后的 TOML replace + sync，注册表与当前 PowerShell 都保留新值，不出现别名删除。
  - `--note=`、`--note=TEXT`、独立备注、空值附带备注，变量值不被误改。
  - TOML 导出导入、脱敏错误、设置、删除及重复 sync 的关键路径。
- 用 `try/finally` 删除测试键和临时目录，并从注册表与当前进程确认无残留。广播失败或清理失败必须如实报告。
- CI 或真实回归未通过时停止 crates.io 与 Tap 发布。

## 5. 发布 crates.io

1. 确认目标版本尚未存在，先执行：

   ```bash
   cargo publish --registry crates-io --locked --dry-run
   ```

2. 在干净工作区发布实际通过上述验收的同一提交：

   ```bash
   cargo publish --registry crates-io --locked
   ```

3. 从官方索引核对版本，并使用独立临时 root 从 crates.io 全新安装，核对 `--version` 和本轮新增命令帮助。
4. 发布失败时不得继续 Tap。版本已发布后不可覆盖；需要变更时发布新版本，不自行 yank。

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
6. 远端推送后执行：

   ```bash
   brew update
   brew install --build-from-source norman-pong/tap/envup
   brew test norman-pong/tap/envup
   envup --version
   ```

7. formula 测试必须隔离 `ENVUP_CONFIG_DIR`，不得启动服务或修改真实环境变量配置。

## 7. 收尾与恢复

- 核实 crates.io 官方索引、静态 crate 的 SHA-256、Tap 远端提交和实际安装命令版本，再更新 `PLAN.md`；不得提前写“已发布”。
- 若更新 `PLAN.md` 或发布技能本身，按项目约定单独验证和提交，不把后续状态提交混入已发布源码。
- 最终报告版本、源码提交、CI run、Windows 回归、crates.io、Tap 提交和实际安装结果，以及仍存在的验证缺口。
- 若 crates.io 已发布而 Tap 失败，明确报告部分完成状态并保留可重试差异；不得假报全部成功，也不得用覆盖已发布 crate 的方式回滚。
