---
name: release
description: 发布 envup 新版本并持续跟进到 crates.io 与 Homebrew Tap 可用。当用户要求整理发布提交、升级版本、跟进发布 CI、执行三平台发布回归、发布 crates.io、更新 brew formula、继续或恢复中断的发布流程时使用；普通开发和文档修改不要自动进入本技能。
metadata:
  internal: "true"
---

# envup 发布流程

## 1. 确认目标、授权与现有状态

先读根目录 `AGENTS.md`、`PLAN.md` 和相关 Lore，确认目标版本、变更范围、平台缺口和历史否决方案。提交、推送、crates.io 发布、Homebrew Tap 提交与推送分别取得授权；真实平台写入、隔离测试账户的凭据操作和本机 Homebrew 卸载重装也需要对应环境授权。本技能自身不授予这些权限。

保护已有工作。若工作区或 Tap 存在无关改动，先隔离或停止相关步骤，不覆盖、不回退。已发布的 crate 不覆盖、不重发、不自行 yank；后续源码变更必须选择新版本。

以下 Bash 示例从 envup 仓库根目录执行（Tap 操作另注明）。按已确认的目标设置 `version`，续跑时设置已有的仓库外 `release_dir` 和 `state`。任一步失败都停止依赖它的操作。

```bash
release_tool="$PWD/.agents/skills/release/scripts/release.py"
python3 "$release_tool" preflight
```

`preflight` 默认只读。`--clean` 增加干净工作区断言，`--homebrew` 增加 `brew` 检查。它检查工程资产、内部技能隐藏性、公共技能兼容性和必要工具，不检查发布凭证是否有效，也不发起网络发布。

续跑时先查看已有状态，不重新猜测阶段：

```bash
python3 "$release_tool" show --state "${state:?}"
```

状态与证据放在仓库外，每个阶段使用独立文件。`show` 只显示摘要，`check` 校验证据哈希，日志是否证明通过仍须人工核对。按首个缺失阶段续跑；重记上游阶段会作废下游记录。

- 已有候选提交：确认版本、干净工作区、提交 SHA 与日志覆盖的内容一致；满足门禁就沿用该提交和日志，不重复改版或提交。日志不足时在同一提交补测。仅无状态时 `init`，已有匹配状态时按 `show` 补缺。
- 已发布 crate、Tap 验收失败：报告部分完成，核对官方源包、索引与 Tap 远端后直接按第 6 节分流。禁止重新走版本、提交或 crate 发布步骤。

## 2. 整理版本与本地门禁

仅需准备新候选时，按 SemVer 更新 `Cargo.toml` 和本包 `Cargo.lock`，不夹带依赖升级。复核最终差异、敏感信息、测试隔离和文档声明。区分实际执行、条件跳过和未运行；找不到 `pwsh` 后的提前返回不算真实 PowerShell 通过。

从 0.6.0 起，核对公共技能的最低版本与 `secret set`、`exec --secret`、`exec --prompt` 示例。验证旧版普通配置、三格式导入导出、旧 profiles 读取、模板拒绝、无值检查和预览。测试与打包在同一 target 目录串行执行，避免打包替换测试正在调用的二进制。

从仓库根目录运行门禁，日志保存在仓库外。任何命令或日志写入失败都应停止，禁止登记成功：

```bash
umask 077
set -o pipefail
release_dir="$(mktemp -d "${TMPDIR:-/tmp}/envup-release.XXXXXX")" &&
{
  cargo fmt --check &&
  cargo clippy --all-targets --locked -- -D warnings &&
  cargo test --all-targets --locked &&
  cargo build --release --locked &&
  cargo package --locked --allow-dirty &&
  git diff --check
} 2>&1 | tee "$release_dir/local.log"
```

新增回归应先证明能针对原缺陷失败，再证明修复后通过。仅有待提交的发布差异且获授权时，使用 Conventional Commits 与 `lore commit` 提交，记录关键取舍、实际验证和未验证范围；未获授权时不要暂存或提交。

确认提交后的内容与通过门禁的差异一致，再在干净候选提交上初始化状态并登记同一份日志；如果内容发生变化，必须重跑门禁：

```bash
state="$release_dir/state.json"
python3 "$release_tool" init --state "$state" --version "${version:?}" &&
python3 "$release_tool" record --state "$state" --stage local --evidence "$release_dir/local.log"
```

## 3. 推送并绑定唯一 CI run

推送前获取远端并确认不会覆盖他人提交。将 `source_sha` 设为台账中的候选提交，找到对应 CI run：

```bash
gh run list --workflow ci.yml --commit "${source_sha:?}" --json databaseId,status,conclusion,url
```

确认唯一匹配后将其 `databaseId` 设为 `run_id`，再跟进该 run：

```bash
gh run watch "${run_id:?}" --exit-status --interval 10
```

后台 watch 的超时必须覆盖排队和最长 job。watch 被杀掉不代表 CI 已结束；继续跟进同一 run，不靠重复查询或 sleep 替代事件通知。失败时读取具体 job 日志，修复后从本地门禁和候选提交重新建立证据，不发布失败或缺失产物的版本。

成功后由脚本再次调用 GitHub API，核实 run 已完成且成功、`headSha` 等于候选提交、三个平台 job 和 `skill` job 全部成功：

```bash
python3 "$release_tool" record-ci --state "$state" --run-id "${run_id:?}" --evidence "$release_dir/ci.json"
```

CI artifact 只保留一天。分别下载同一 run 的三平台 release 二进制并登记 SHA-256：

```bash
gh run download "${run_id:?}" --name envup-windows-x86_64 --dir "$release_dir/windows" &&
gh run download "$run_id" --name envup-linux-x86_64 --dir "$release_dir/linux" &&
gh run download "$run_id" --name envup-macos-aarch64 --dir "$release_dir/macos" &&
python3 "$release_tool" record-artifact --state "$state" --platform windows --path "$release_dir/windows/envup.exe" &&
python3 "$release_tool" record-artifact --state "$state" --platform linux --path "$release_dir/linux/envup" &&
python3 "$release_tool" record-artifact --state "$state" --platform macos --path "$release_dir/macos/envup"
```

登记时脚本从已核实的 run 再下载对应平台的产物，比对二进制 SHA-256。下载失败、产物过期或哈希不同都须停止，禁止用本地编译替代。已登记且可追溯的同一份产物无需重复下载。

## 4. 完成三平台真实证据

发布前，`windows`、`linux`、`macos` 三个阶段都必须有通过且清理完成的证据。可以复用本轮较早对**同一 `source_sha`、同一 CI artifact、相同输入和等价环境**完成的可追溯结果；源码、artifact、输入或覆盖范围变化时必须重验，旧提交结果不能复用。

每个平台结果使用 JSON，至少包含：

```json
{
  "schema": 1,
  "platform": "windows|linux|macos",
  "version": "<version>",
  "source_sha": "<40 lowercase hex>",
  "artifact_sha256": "<64 lowercase hex>",
  "regression_ok": true,
  "cleanup_ok": true,
  "coverage": ["actual_entry_points", "native_credentials", "secret_exec", "credential_cleanup"],
  "gaps": ["full_logout_login"]
}
```

从 0.6.0 起，每个平台还需要下列实测证据。获准后，在专用测试用户和隔离配置中用虚构值手动验证；`ENVUP_CONFIG_DIR` 无法隔离系统凭据或会话。缺环境或授权时停止发布，不能将测试替身、交叉编译或缺口登记为通过。

- `native_credentials`：在 macOS Keychain、Linux Secret Service、Windows Credential Manager 分别核验隐藏输入、保存、状态、轮换和明文迁移。核对配置与导出无私密值；不可用时不落明文。
- `secret_exec`：普通执行不取凭据，显式映射、按环境选择和标准输入只交给目标程序。用只返回退出码的可信消费者验证结果；记录真实 `op`、`bw` 覆盖情况和未测项。
- `credential_cleanup`：解绑、删除、重试，回查原生条目、平台测试键与 `cleanup_pending`，确认无残留。证据中只记录操作、结果与清理，禁止记录值、长度、备注或环境转储。

从 1.0.0 起，公共技能最低版本为 1.0.0。三平台各自还需下列证据，写入 `coverage`。实际执行情况另附脱敏记录。

- `actual_entry_points` 通过真实 shell、用户会话和新进程核对变化。`recovery` 验证漂移或中断后的恢复与重复同步。
- `scoped_delivery` 验证共享环境、两个项目及最小注入。`audited_grants` 核对授权、拒绝、撤权、结果及日志脱敏。
- `portable_migration` 与 `encrypted_migration` 使用其他平台导出的普通文件和加密备份，核实预览、冲突、引用、系统凭据回读和重新授权。
- `session_sharing` 在隔离环境用虚构键做逐键确认和拒绝、原生库轮换、新进程继承、撤回、删除、重复恢复及回查。对照未共享值不进入会话，确认无原文进入配置、派生文件和审计。macOS 核实 launchd 恢复，Linux 核实用户服务且 environment.d 中没有共享值，Windows 另验明文注册表二次确认、取消和清除。跨设备恢复不得自动共享。
- macOS 另需 `launch_agent_restore`，重载原始 plist，核实正确配置来源及登录恢复。至少一个平台需 `isolated_clipboard`，在独立剪贴板上交互确认、回读虚构值并清空。不能触碰用户剪贴板。

Windows 还必须包含 `"process_adapter":"temporary_cmd_forwarder"`。逐一将 `platform` 设为 `windows`、`linux`、`macos` 登记，脚本会核对版本、源码、artifact、回归、清理和缺口：

```bash
python3 "$release_tool" record-platform --state "$state" --platform "${platform:?}" --evidence "$release_dir/$platform-result.json"
```

完整注销重登、桌面 ShellExecute/GUI 等未覆盖路径必须进入 `gaps` 和最终报告，不得被 `regression_ok` 隐含覆盖。若本轮修改登录持久化、启动集成或 GUI 相关路径，相应专项验收是必做覆盖，不能继续记为可接受缺口。

### Windows PowerShell 5.1

优先使用既定 `WindowsTest1787`，只使用获授权的隔离环境、临时配置目录和专用虚构键。不得使用真实 `Path`、用户秘密、启动文件或已有受管键。

使用版本控制中的脚本：

- `.agents/skills/release/scripts/windows-regression.ps1`
- `.agents/skills/release/scripts/windows-cleanup.ps1`

回归脚本要求传入 `ArtifactPath`、`ExpectedSha256`、`ExpectedVersion`、`SourceSha` 和仓库外的 `ResultPath`。它在任何注册表写入前核对 artifact，使用 `ENVUP_CONFIG_DIR` 隔离配置，通过 `init powershell` 加载集成，不运行 `setup`，不写 PowerShell profile。复杂 SSH 命令使用 `-EncodedCommand`，执行策略只对本次进程设置。

脚本保持已验证的原生 PowerShell `& envup` 与临时 `.cmd` 转发，不再引入 .NET ProcessStartInfo/PInvoke 观测层。`.cmd` 只转发参数和 stdin，仍执行同一 CI exe；该适配不得描述为桌面交互 ShellExecute 验收。

覆盖版本、`status` 零写入与无值输出、真实补全、大小写同步、备注与空值、TOML、脱敏、列表、重复 `sync` 和清理。脚本输出 `WINDOWS_REGRESSION_OK` 后，再从独立清理入口删除上传目录并输出 `REMOTE_CLEANUP_OK`；清理脚本把结果中的 `cleanup_ok` 置为 `true`。`OwnsProbes` 只能在本轮已经取得测试键所有权后使用，已有用户键不得删除。清理失败就是发布失败。

Windows 脚本仅覆盖上述常规项目。上传目录清理前，用同一 artifact 在单独的临时配置中完成凭据专项与清理。保留两份原始证据，核对版本、源码和产物哈希一致后汇总为 `record-platform` 的输入；只有两部分都成功才写入相应覆盖项和整体成功标记。

失败时可用同一 `record` 或 `record-platform` 命令的 `--outcome failed` 保存失败证据；修复后重跑并替换该阶段，不能跳过。

## 5. 发布并验收 crates.io

先确认目标版本尚不存在，并验证所有前置证据：

```bash
python3 "$release_tool" check --state "$state" --target crates --clean &&
cargo publish --registry crates-io --locked --dry-run
```

在干净工作区发布实际通过上述验收的同一提交：

```bash
set -o pipefail
cargo publish --registry crates-io --locked 2>&1 | tee "$release_dir/crates-publish.log" &&
python3 "$release_tool" record --state "$state" --stage crates --evidence "$release_dir/crates-publish.log"
```

发布结果不明时先查询 crates.io，不能盲目重试。发布失败不得继续 Tap；crate 一旦记录为已发布，状态脚本禁止重写前序证据，后续修复必须建立新版本和新状态。

用带明确 User-Agent 的 crates.io API 核对版本、`yanked=false` 和 checksum；从 `https://static.crates.io/crates/envup/envup-<version>.crate` 下载官方源包，确认 SHA-256 与 API 完全一致。

使用独立且全新的 `CARGO_HOME`、安装 root 和显式官方索引：

```bash
install_root="$(mktemp -d "${TMPDIR:-/tmp}/envup-install.XXXXXX")" &&
CARGO_HOME="$install_root/cargo-home" \
CARGO_REGISTRIES_CRATES_IO_INDEX='sparse+https://index.crates.io/' \
cargo install envup --version "${version:?}" --locked --registry crates-io --root "$install_root/root"
```

日志必须显示官方 `crates.io index`，不得把 `rsproxy-sparse` 等镜像记为官方索引验收。核对 `--version` 和本轮新增命令帮助，保留脱敏验证日志并登记：

```bash
python3 "$release_tool" record --state "$state" --stage crates_verify --evidence "$release_dir/crates-verify.log"
```

## 6. 发布并验收 Homebrew Tap

阅读 Tap 的 `AGENTS.md`，确认工作区干净并遵守其 Lore 与提交约定。确认 crates 官方验收已完成：

```bash
python3 "$release_tool" check --state "$state" --target tap
```

从 crates.io 官方静态地址重新计算源包 SHA-256，核对远端 `Formula/envup.rb` 的 URL、SHA-256 和 Tap README 版本表。不得使用本地打包文件或镜像值。

远端安装验收失败时先看失败日志，区分环境、公式和 crate 问题。若 `tap` 已推送且远端内容正确，执行 `check --state "$state" --target tap_verify`，修复验收环境后仅重跑远端安装和测试，不改公式、不重复提交或推送。若问题在 crate 源码，停止该版本的恢复。只有首次发布或确认 Tap 差异时才修改相应文件并执行下列本地验证和推送步骤。

在 Tap 根目录运行：

```bash
./script/verify &&
brew livecheck norman-pong/tap/envup
```

`./script/verify` 会安装或更新本机软件包，不是只读检查。formula 测试必须隔离 `ENVUP_CONFIG_DIR`，不得启动服务或修改真实环境变量配置。

使用 Homebrew 公式习惯提交，例如 `envup 0.6.0`，经授权后推送。保存包含提交 SHA 的推送证据并登记 `tap` 阶段。

远端推送后执行 `brew update`，核对 Tap 本地与远端均为刚推送的提交，再实际安装：

```bash
brew install --build-from-source norman-pong/tap/envup &&
brew test norman-pong/tap/envup &&
envup --version
```

`already installed`、`up-to-date` 或复用本地 formula 都不算远端安装验收。若同版本已经安装，在获授权的本机验收环境先 `brew uninstall envup` 移除 Homebrew 包，再执行安装，或使用等价隔离 Homebrew；这不是运行 `envup uninstall`，不得触碰用户 envup 配置。保存验证日志并登记 `tap_verify`。

Tap 的 autobump、test-bot 和 pr-pull 是独立自动化路径，不与本手工发布链混用。若选择 PR/bottle 路径，必须另行明确等价门禁和证据，不能把仅打开的 PR 当作已发布。

## 7. 收尾、续跑与改进

核实 crates.io 官方索引、静态 crate SHA-256、Tap 远端提交和实际安装版本后，再更新 `PLAN.md`；不得提前写“已发布”。`PLAN.md` 或技能更新按项目约定单独验证和提交，不把后续状态提交混入已发布源码。登记 `documented` 后运行：

```bash
python3 "$release_tool" check --state "$state" --target complete
```

最终报告版本、源码提交、CI run、三平台 artifact 与回归、crates.io checksum、Tap 提交、实际安装结果和全部剩余缺口。

若 crates.io 已发布而 Tap 失败，明确报告部分完成状态，从现有状态继续 Tap；不得假报全部成功，也不得覆盖 crate。若状态文件丢失，只能依据可核对的权威外部证据重建，不能凭空补写通过记录。

出现门禁误判、重复失败或用户纠正时，先定位是检查缺失、未执行还是证据读取错误，再把稳定且限于本项目的改进合并到代码、脚本、CI 或对应技能。为正常路径、拒绝路径和相邻不误用场景更新 `evals/evals.json`，尽量做独立会话对照；无行为对照时只报告静态改进。
