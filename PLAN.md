# envup 实施计划

更新时间：2026-12-30

当前阶段：0.6.0 已发布到 [crates.io](https://crates.io/crates/envup/0.6.0) 和 [Homebrew Tap](https://github.com/Norman-pong/homebrew-tap/commit/aba7f5aa20038ea8e6f73419322908686a12b36d)。新增系统凭据存储、按需执行、显式 Profile、三格式转换、无值预览与检查、审计和模板。沿用版本 1 配置，旧配置缺省私密绑定与 Profile 均为空。使用新字段后应统一升级二进制和 Shell 集成。

### 0.6.0 发布与验收

发布源码 `b1ed816` 对应 [CI run 52679279855](https://github.com/Norman-pong/envup/actions/runs/52679279855)，三平台构建与 Skill 检查全部通过。本机通过格式检查、Clippy、Rust 测试、release 构建、离线打包和 51 项发布脚本测试。本机缺少 PowerShell，相关包装器测试按条件跳过；实际 PowerShell 5.1 回归在 Windows 上完成。

三平台均使用该次 CI 的二进制，实测原生凭据保存、轮换与迁移（`native_credentials`）、显式映射、Profile 和标准输入（`secret_exec`）、凭据删除与清理回查（`credential_cleanup`）。测试键和临时资源已清理。

| 平台 | CI 二进制 SHA-256 | 实测范围 |
| --- | --- | --- |
| macOS arm64 | `b0b4905bba2934103111040bf15d66911661cab600ff6c560ba43ca831efe36b` | 当前账户使用临时 HOME、Keychain 和 Zsh 配置，验证 launchd 继承、漂移修复、迁移中断与正常恢复。原登录服务已恢复，原钥匙串偏好未变。 |
| Ubuntu 22.04 x86_64 | `0ea4d925a9ae987b4b81261368ab7ee4b4fee0e9459e86abcbe0742e602e2683` | 隔离 D-Bus 和 Secret Service，验证 Bash、真实 systemd 用户会话、新进程继承、迁移恢复与清理。 |
| Windows x86_64 | `67a4d2522288a444c429950c7833a37c0fed8d1cafbde6326e0d50a2d90dc1d7` | PowerShell 5.1 通过临时 `.cmd` 转发同一 exe，验证补全、注册表与进程同步。SSH 会话写入或回读失败时未回退到明文；已登录桌面中的普通权限任务完成 Credential Manager 验收、待处理项清理和迁移恢复，任务已删除。 |

crates.io API、官方索引与静态源包 SHA-256 一致：`8784b8aee7e6998ec38e7893c8f478cc283c3dc3bba89dc0fc73a3f565994635`。使用全新 HOME、CARGO_HOME 和安装目录从官方索引安装，通过版本和命令帮助检查。Tap 提交 `aba7f5a` 经 `brew update` 核对后，移除本地验证安装的 0.6.0，按远端公式重新从源码构建。安装收据与 Tap 提交一致，`brew test`、版本和用户会话检查通过。

未覆盖：三平台完整注销重登、Windows 桌面 ShellExecute/GUI、真实 1Password `op` 和 Bitwarden `bw` 调用。

### 历史发布与验收

0.5.0 已发布到 crates.io 和 Homebrew Tap。0.5.0 新增通用 envup Agent Skill 与零写入、无值的 `status [KEY] [--json]`；公共 Skill 的默认发现与通用安装已在 CI 验收，内部发布技能不进入公共发现。发布源码提交 `1277e73` 对应 CI run `52048017822`，Skill 以及 macOS 26 arm64、Ubuntu 22.04、Windows 的格式、Clippy、测试、release 构建和产物上传全部通过；macOS 本机 144 项测试、格式、Clippy 与 release 构建也通过。此前 macOS 15 任务两次未分配 runner，macOS 14 已于 2026-11-02 退役，相关候选 run 均未作为发布依据；最终 macOS 26 arm64 任务实际执行并通过架构断言。

WindowsTest1787 已在 PowerShell 5.1 下核验同一 CI artifact SHA-256 `20abd835ce96c28f9cc4aa5fde5cb75868f291ee5051fdcbb9147f9e7eb31fe4`，复用上一轮成功的临时 `.cmd` 转发与补全 completer 适配，执行同一 CI exe。真实回归覆盖三种版本调用、`status` 零写入、单键与无值输出、`TabExpansion2` 补全、注册表、当前进程、TOML、备注、空值、脱敏、列表和重复 sync，输出 `WINDOWS_REGRESSION_OK` 与 `REMOTE_CLEANUP_OK`；默认 envup 配置、注册表测试键和上传目录均无残留，未将其记为桌面交互 ShellExecute 验收。crates.io 官方索引全新 `CARGO_HOME` 安装、API checksum 与静态源包 SHA-256 `c07a78f99133520a84c64976ea85907129ba138633441d9c49fa681336e58f56` 核对通过；Tap 提交 `3466515` 已推送，卸载本机 Homebrew 包后执行远端 formula 的实际源码安装、`brew test`、版本与 `status --help` 检查通过；livecheck 在提交前已显示 `0.5.0 ==> 0.5.0`。

Linux 最终回归在 Ubuntu 22.04 x86_64 完成，139 项测试、并发 20/20、真实并发探针 17/17、systemd 456/456 和清理 21/21 全部通过且无残留；这些结果不替代完整注销重登周期。

2026-12-30 的工程流程改进不改变已发布的 0.5.0 crate。内部新增开发与发布技能、仓库外发布状态台账、三平台 artifact/源码绑定、证据哈希校验和版本化 Windows PowerShell 5.1 回归脚本；后续发布默认要求三平台真实回归与清理证据，同一源码和同一 CI artifact 的可追溯结果可以复用，旧提交或本地另行构建不能替代。完整注销重登与桌面 ShellExecute/GUI 仍须作为独立覆盖或明确缺口记录，涉及这些路径的变更不得跳过对应专项验收。本轮只验证流程资产，不执行真实发布或三平台真实写入。

0.4.1 的历史发布中，新增 `get` 变量名动态 Tab 补全与 `version` 子命令，并保留 `--version`、`-V`。补全仅提供 `config.toml` 的受管键名，不输出值或备注，配置缺失或无效时安静返回空变量候选且不写配置或平台会话。发布源码提交 `be98004` 对应 CI run `51919023808`，三平台格式、Clippy、测试、release 构建及产物上传全部通过；macOS 本机格式、Clippy、全部测试、release 构建、crate 打包及 release 二进制版本与补全验收通过。首轮 CI 暴露 Bash 5 测试驱动未传当前词的问题，修正后重新执行完整门禁并全绿，旧 run 未作为发布依据。

WindowsTest1787 已在 PowerShell 5.1 下核验同一 CI artifact SHA-256 `0bcdae118641ee9ff57e5df972d260c67a851f889cca56ee75504ef40f4971ff`，使用临时 `.cmd` 转发同一 CI exe，并将该受限环境中的补全 completer 路径适配到同一 `.cmd`，完成三种版本调用、真实 `TabExpansion2` 补全、注册表、当前进程、TOML、备注、空值、脱敏、列表与重复 sync 回归并清理；未将其记为桌面交互 ShellExecute 验收。crates.io 官方索引全新 `CARGO_HOME` 安装、API checksum 与静态源包 SHA-256 `7b576673eced529733153a0213ae9920a16674cedea5ace40fedbc84923f4c8d` 核对通过；Tap 提交 `105399b` 已推送，远端 formula 的实际源码重装、`brew test`、livecheck、版本与 `get` 补全检查通过。

0.2.0 的 `setup` 简化安装流程已通过自动化、三平台 CI、官方索引全新安装与 macOS 隔离端到端验收，Windows/Linux 真实入口已在 WindowsTest1787 和 dev:gerrit 验收并清理。本轮 Linux 隔离自动化验收已于 2026-12-25 在 Ubuntu 22.04 x86_64、Rust 1.100.1 下完成，114 项测试、Clippy、格式检查和 release 构建通过，systemd 测试使用伪 systemctl。Linux systemd 真实用户会话验收未完成，三平台真实注销重登周期未单独执行。

## 1. 项目定位

envup 是一个本地、跨平台的用户环境变量管理工具。普通变量同步到当前 shell 和操作系统用户会话；私密值按显式选择交给本次子进程。

一句话定位：

> Keep your environment in sync, across shells and operating systems.

### 核心目标

- 一份配置作为唯一权威来源，shell 和系统会话是可重新生成的同步目标。
- 日常操作保持简单：首次运行 `setup`，之后使用 `set`、`unset`、`list`；`sync` 用于手动修改与故障恢复。
- 支持 Fish、Bash、Zsh 和 PowerShell。
- 支持 macOS launchd、Linux systemd 用户管理器、Windows 当前用户环境。
- 删除与设置具有完整对称语义，能够清理 envup 遗留的旧值。
- 原子写入、并发保护、敏感值脱敏、明确的部分失败报告。
- 所有平台行为均可测试，自动化测试不修改开发者真实环境。

### 非目标

- 不修改任意已经运行的普通进程；普通进程只能继承启动时的环境。
- 不管理系统级环境、其他用户环境或需要管理员权限的配置。
- 不做项目目录级环境切换；这类需求交给 mise、direnv 等工具。
- 不自建凭据加密、密钥托管或云同步服务。外部凭据通过用户已有的 1Password 或 Bitwarden CLI 只读访问。
- 不提供 PATH 拼接、去重等特殊操作；PATH 仅作为普通变量处理。
- 未经用户运行 `setup`、显式求值 `init` 或自行编辑配置，不修改 shell 启动文件。

## 2. 命令设计

| 命令 | 行为 |
| --- | --- |
| `envup set KEY VALUE [--note TEXT]` | 写入持久配置并同步系统会话；通过 shell 集成更新当前 shell；省略备注时保留原备注 |
| `envup set KEY --stdin [--note TEXT]` | 从标准输入读取普通值，仍会明文持久化并同步到用户会话 |
| `envup set KEY --note TEXT` | 只更新已有变量的备注，不重写变量值或平台会话；空备注清除 |
| `envup unset KEY` | 从配置、当前 shell 和系统会话删除；同时删除显示策略和备注；操作幂等，无需 `--force` |
| `envup get KEY [--json] [--reveal]` | 从权威配置读取单键；默认脱敏，`--reveal` 输出无附加换行的原始值 |
| `envup status [KEY] [--json]` | 零写入查询配置、当前进程、平台会话、集成和恢复状态；不输出值或备注，不创建目录或锁文件；指定键时 `issues` 只覆盖该键及全局集成/恢复状态 |
| `envup secret set KEY [--confirm 或 --stdin]` | 默认隐藏输入，可二次确认或从受保护的非终端管道读取，禁止私密值位置参数 |
| `envup secret link KEY REFERENCE` | 登记只读外部引用，不在登记时取值 |
| `envup secret list` / `envup secret status [KEY]` | 离线列表或可用性查询，可用 `--json`；只显示名称、提供方、状态、日期和清理提示 |
| `envup secret migrate KEY [--dry-run]` | 将普通变量迁移到系统凭据库，核对后清理明文与会话 |
| `envup secret unset KEY` / `envup secret cleanup` | 删除本地凭据或解除外部引用；重试未完成的凭据清理 |
| `envup exec [OPTIONS] -- COMMAND [ARGS...]` | 按本次请求构建子进程环境，可选择普通变量、Profile、私密映射和 stdin 来源 |
| `envup profile create/list/show/set/bind/unset/delete` | 管理显式选择的普通值与私密别名映射，不自动按目录切换 |
| `envup diff LEFT RIGHT [--json]` | 比较两组目标，只显示名称、不同或缺失侧 |
| `envup check [KEYS...] [--secret KEY] [--profile NAME] [--json]` | 检查配置依赖与凭据元数据；缺失、过期或未确认时退出 3 |
| `envup audit [--json] [--fail-on-issues]` | 检查潜在明文、到期提醒和待清理状态；指定失败选项时有发现退出 3 |
| `envup list [--issues] [--json] [--fail-on-issues]` | 列出受管变量一致性；`--fail-on-issues` 在发现问题时返回 3 |
| `envup setup` | 检测 shell，安装启动集成并执行首次平台同步；重复执行幂等 |
| `envup setup --shell SHELL` | 显式选择 Fish、Bash、Zsh 或 PowerShell，覆盖 `$SHELL` 检测 |
| `envup setup --dry-run` | 展示启动文件和平台操作，不创建目录、锁文件或任何集成 |
| `envup sync` | 以配置为目标状态重放同步，安装或修复平台集成，并清理已知的陈旧变量 |
| `envup sync --dry-run [--json]` | 预览写入和删除的键名与集成计划，不执行平台操作 |
| `envup init SHELL` | 高级入口：输出 shell 集成代码，不写文件；从主命令帮助隐藏 |
| `envup import fish [--skip-path] [--dry-run] [--json] PATH` | 从旧 Fish 环境文件导入持久配置；不执行或 source 原文件；`--skip-path` 显式跳过独立 PATH 操作并逐行警告 |
| `envup import bash [--dry-run] [--json] PATH` / `envup import zsh [--dry-run] [--json] PATH` | 从 Bash/Zsh 文件导入字面 `export KEY=VALUE`；不执行或 source 原文件 |
| `envup export [--format FORMAT] [--redacted 或 --keys-only]` | 默认明文导出普通变量；支持 TOML、JSON、dotenv 和不可恢复的模板 |
| `envup import FORMAT [--merge] [--force] [--dry-run] [--json] PATH` | 三格式默认替换普通变量及其元数据；保留本地凭据、Profile 和运行状态，之后运行 `sync` |
| `envup template NAME` | 输出 docker、github、openai、postgres、ssh 中指定的空值样例 |
| `envup uninstall [--shell SHELL] [--dry-run]` | 移除 envup 拥有的 Shell/平台集成并清除受管会话变量，保留 `config.toml`，失败后幂等重试 |

交互式 TUI、远程同步、隐式 Profile 切换和插件系统不在本版范围内。

### 命令语义

- 变量名统一校验为 `[A-Za-z_][A-Za-z0-9_]*`，避免 shell、`=` 和平台 API 的注入或兼容问题。
- 空字符串是合法值，与未设置严格区分；NUL 不可作为名称或值的内容。
- `set --stdin` 与位置参数 `VALUE` 互斥；标准输入只移除末尾一个换行，其他内容按原值处理。
- `set KEY --note TEXT` 只修改已有变量的用户备注，不要求重复提供变量值，不写平台会话；普通值更新省略 `--note` 时保留备注，空备注清除，`unset` 删除备注。
- `unset` 可以清除配置已经不存在、但状态记录或系统会话中仍存在的变量。
- 直接调用二进制无法修改父 shell。没有 shell 包装时，其余目标仍执行，并明确提示当前 shell 未更新。
- `list` 默认表格只展示脱敏目标值和用户备注；正常时不重复显示所有目标的 `ok`，存在异常或指定 `--issues` 时展开 `SHELL`、`SESSION` 和同步诊断。`--json` 始终包含完整状态并使用带版本的 schema，`--fail-on-issues` 发现问题时返回 3。
- `get` 只读取权威配置；空值与缺失严格区分，默认脱敏，`--reveal` 不附加换行且必须显式指定。
- `exec` 默认继承父环境，应用全局普通值，移除陈旧受管键和同名私密键。`--clean` 从空环境开始，`--keep` 只与它配合；`--only` 选择全局普通值，显式 `--profile` 和 `--env` 依次覆盖普通值。`--require` 检查最终目标名称。
- 只有 `--secret [TARGET=]SOURCE`、`--stdin-from SOURCE` 和显式 Profile 绑定会为子进程取凭据；同一来源只取一次。`--prompt TARGET` 隐藏输入且不保存。目标冲突、缺失、过期或取值失败时不启动子进程。`--dry-run [--json]` 不取值、不提示、不启动。命令参数按操作系统参数传递，保留子进程退出状态。
- `get --json`、`status --json`、`list --json` 和导入 dry-run JSON 提供稳定机器错误码，警告进入结构化 `warnings`，不混入表格。
- `status` 使用无值 schema，区分 `process` 与平台 `session`；已有锁在整个观察期间持有共享读锁，无锁时在平台读取后再次检查并在必要时加锁重读，不创建任何存储文件。诊断详情仍由 `list` 提供，配置与状态解析错误只报告路径、字节位置和 schema 提示，不回显标量内容。

### Agent 使用优化

1. 第一阶段提供 `status [KEY] --json`，用零写入、无值的单键状态替代初检中的环境转储和全量列表。
2. 第二阶段评估 `setup`、`set`、`unset`、`sync --json` 的逐目标结构化结果，明确保存、应用、进程可见性和重启要求。
3. 0.6.0 引导用户直接完成隐藏输入。公共技能只提供必要命令与恢复提示，安装、初始化、凭据操作和接收值的目标程序均需在授权范围内。

## 3. 状态模型与文件布局

### 权威配置

Unix（包括 macOS）：

```text
$XDG_CONFIG_HOME/envup/config.toml
```

未设置有效 XDG 路径时使用：

```text
~/.config/envup/config.toml
```

Windows：

```text
%APPDATA%\envup\config.toml
```

配置格式采用带版本号的 TOML：

```toml
version = 1

[variables]
EDITOR = "nvim"
TEAM_ID = "demo"

[sensitive]
TEAM_ID = true

[notes]
EDITOR = "默认编辑器"
```

- `variables` 是普通同步变量的唯一权威来源。`secrets` 只存 `native:<32 位小写十六进制 ID>`、`op://vault/item/field` 或 `bw://UUID` 引用与可选非秘密备注、过期和轮换日期。`profiles` 存普通明文与目标到私密名称的绑定。
- `sensitive` 是显示策略，不是另一份变量存储；显式设置优先于名称和值启发式判断。
- `notes` 是可选用户备注，只能引用受管键；备注不是环境值，不参与 Shell 或平台同步。
- 配置必须原子替换，临时文件与目标文件位于同一文件系统。
- Unix 配置目录默认权限为 `0700`，配置与状态文件为 `0600`；Windows 使用当前用户配置文件目录的 ACL。
- 写入时强制收紧为上述私有权限，避免继承过宽的旧权限；崩溃后不得留下半份配置。

### 运行状态

同目录下的 `state.toml` 只记录 envup 已管理或尚待清理的键，以及必要的待恢复信息，不保存变量值。

状态文件不是第二份权威配置：

- 当前配置与上次已管理键的并集决定 `sync` 需要检查的范围。
- 新变量即使写入后崩溃，也会因存在于配置中而在下次同步。
- 已删除变量只有在所有必要目标确认清除后，才从状态中移除。
- 不扫描或删除不属于上述并集的用户变量。
- `credential_cleanup` 只记录可能待删除的原生条目 ID。清理在锁内对照配置排除活跃引用；卸载前必须完成此项清理。

### 派生文件

- macOS：`~/Library/LaunchAgents/com.zhimingcool.envup.plist`。
- Linux：`~/.config/environment.d/60-envup.conf`。
- Windows：`HKCU\Environment` 中的受管值。

这些文件和平台会话值全部由 envup 生成或更新，可依据配置重建，不能成为独立配置入口。

## 4. 同步与失败恢复

普通变量变更按以下顺序执行：

1. 校验名称、值、命令参数和配置版本。
2. 获取用户级锁，串行化配置和状态变更。
3. 读取配置与状态，预检当前平台后端是否可用。
4. 原子写入权威配置。
5. 更新操作系统用户会话和必要的派生集成文件。
6. 所有必要目标成功后更新运行状态。
7. shell 包装函数仅在核心命令整体成功时应用返回的当前 shell 变更。

环境写入不是分布式事务，不承诺跨目标自动回滚：

- 任一目标失败，命令返回非零，并按目标列出成功、失败和未执行项。
- 已经成功的目标保留，不通过可能再次失败的反向操作制造更多漂移。
- 部分失败时保留恢复所需状态，提示用户运行 `envup sync`。
- 人类可读信息写标准输出，诊断写标准错误；供 shell 求值的隐藏协议与人类输出严格分离。
- 错误信息不得回显敏感值，外部命令错误需脱敏后保留退出状态和目标信息。

`sync` 必须可重复执行，重复执行不得重复安装 LaunchAgent、扩大文件、追加重复配置或改变已一致变量的值。

私密写入先登记清理 ID，再写系统凭据库并回读核对，最后切换绑定并删除旧条目。失败时保留可恢复记录，使用 `secret cleanup` 重试。迁移在确认新凭据后移除原明文、备注和显示策略，清理平台与集成 Shell。直接执行时保留待清键，登录恢复不能提前消费交互式 Shell 的清理任务。`sync` 和登录恢复均不取凭据。已运行进程、历史和备份可能仍有原值，应轮换。

## 5. Shell 集成

普通安装使用：

```bash
envup setup
```

`setup` 默认从 `$SHELL` 检测 shell，可通过 `--shell` 显式覆盖；Windows 未提供 `$SHELL` 时默认使用 PowerShell。启动文件位置：

- Fish：`$XDG_CONFIG_HOME/fish/conf.d/envup.fish`，未设置有效 XDG 路径时使用 `~/.config/fish/conf.d/envup.fish`。
- Bash：`~/.bashrc` 和一个登录启动文件；优先复用已有 `.bash_profile`、`.bash_login` 或 `.profile`，均不存在时创建 `.bash_profile`。
- Zsh：`$ZDOTDIR/.zshrc`，未设置时使用 `~/.zshrc`。
- PowerShell：当前用户、当前 PowerShell 版本的 profile。

Fish 使用独立文件；Bash 同时安装交互与登录入口；其他 shell 向已有启动文件追加带唯一标记的集成块。已有内容必须保留，重复执行不得追加第二份，符号链接本身不得被原子替换破坏。无法识别的 Fish 文件或不完整、重复的 envup 标记块必须报错并停止写入。`--dry-run` 只展示操作，不得创建配置目录、锁文件或启动文件。

`setup` 写入 shell 集成后，复用带同一把用户锁的 `sync` 核心完成首次平台同步。平台失败时必须报告 shell 已成功而平台未完成，并保留 `sync` 恢复路径。成功后明确提示用户重开终端，不能声称已经修改父 shell。

`uninstall` 先规划并校验全部启动文件，再移除确认属于 envup 的集成和平台受管值；Bash 扫描全部交互与登录候选文件。保留用户内容、符号链接和 `config.toml`，失败保留原状态并提示重跑 `envup uninstall`，成功清理状态文件。dry-run 不获取锁或调用任何平台写入。macOS 仅卸载归属已确认的 LaunchAgent；Linux 删除专用 environment.d 文件后每次都重载，确保上次失败可恢复。

高级或自定义安装仍可显式求值：

```bash
envup init fish
envup init bash
envup init zsh
envup init powershell
```

`init` 输出静态包装函数和由 `clap_complete` 生成的动态补全注册引导，从主命令帮助隐藏；普通文档以 `setup` 为唯一安装入口。Tab 候选必须由当前二进制的 Clap 元数据生成，不为各 shell 单独维护命令或参数清单；隐藏的 `init` 和内部协议不得出现在候选中，重复求值不得产生重复候选。

包装函数负责：

- 调用真实二进制并保留退出状态。
- 在启动时从权威配置加载变量。
- 在 `set`、`unset`、`sync` 和 `secret migrate` 成功后更新父 shell。预览直接输出，不进入求值协议。
- 对 Fish、Bash、Zsh 和 PowerShell 分别使用严格的参数引用与值编码。
- 将命令替换、引号、反引号、美元符号、空格、换行和 Unicode 视为数据，而非脚本。

不能通过拼接未经转义的值构造 `eval`、`source` 或 `Invoke-Expression` 输入。隐藏 shell 协议只接受预定义操作和经过验证的数据。

## 6. 平台后端

### macOS

- 即时读取：`launchctl getenv`。
- 即时设置与删除：`launchctl setenv`、`launchctl unsetenv`。
- 登录恢复：单个 LaunchAgent 调用 envup 的内部恢复入口。
- 安装与更新：校验已有服务归属，使用当前 launchd bootstrap/bootout 语义，避免重复加载。
- 外部命令设置超时，标准输出和标准错误按敏感信息规则处理。

### Linux

- 即时读取：`systemctl --user show-environment`。
- 即时设置与删除：`systemctl --user set-environment`、`systemctl --user unset-environment`。
- 登录恢复：生成单一 `environment.d` 文件。
- 无可用 systemd 用户管理器时明确报告该目标不可用，不静默退回只写 shell 配置。
- 兼容性与换行、转义行为以目标发行版的真实 systemd 版本验证。

### Windows

- 直接通过 Win32 注册表 API 读写 `HKCU\Environment`，不使用 `setx`。
- 设置后使用 `SendMessageTimeoutW` 广播 `WM_SETTINGCHANGE`，不得无限等待。
- 默认写入 `REG_SZ`，值按字面处理，不隐式展开 `%VAR%`。
- 使用 PowerShell 包装函数更新当前 shell。
- Windows 名称比较遵循平台的大小写不敏感语义，并拒绝配置内会造成冲突的键。
- 广播只通知愿意刷新环境的应用，不承诺已运行进程立即更新。

## 7. 敏感信息与日志

- 默认根据变量名中的 `KEY`、`TOKEN`、`SECRET`、`PASSWORD`、`PASS`、`SESSION` 等信号及常见令牌格式脱敏。
- `[sensitive]` 可显式覆盖启发式结果。
- `list`、错误、诊断和同步摘要不显示完整敏感值，不泄露敏感值的实际长度；`list` 仅对超过 8 个字符的敏感值保留前后各 4 个字符，中间使用固定 `****`，更短的值完全遮盖。
- `list` 表头下方显示分隔线，各列按终端显示宽度对齐，非敏感值也限制显示宽度，控制字符安全转义。
- 不记录 shell 载荷中的真实敏感值，不把真实用户配置用于测试快照。
- 私密值使用 `secret set` 或一次性 `exec --prompt`，不可用时禁止回落为普通明文。系统库为 macOS Keychain、Linux Secret Service、Windows Credential Manager。外部引用只调用固定参数的 `op` 或 `bw`，限制时间和输出量。
- `--expires YYYY-MM-DD` 从该 UTC 日期起阻止使用，提前七天提醒；`--rotate-after DAYS` 只提醒。普通 `get --reveal`、导出、恢复、补全与无值检查不解析私密值。

## 8. 建议代码结构

```text
src/
  main.rs                 入口与顶层错误输出
  cli.rs                  clap 命令定义
  app.rs                  set/unset/list/sync 用例编排
  config.rs               配置、状态、校验和原子持久化
  credential.rs           系统库与外部提供方适配
  secret.rs               私密输入、元数据和命令分派
  secret/transaction.rs   写入、迁移、轮换和清理
  exec.rs                 子进程计划、预检与执行
  profile.rs              变量组、映射和差异
  inspection.rs           检查、审计和同步预览
  formats.rs              格式转换和模板
  redact.rs               敏感信息判断与显示
  shell/
    mod.rs                shell 集成统一接口
    fish.rs
    bash.rs
    zsh.rs
    powershell.rs
  platform/
    mod.rs                平台后端接口与结果模型
    macos.rs
    linux.rs
    windows.rs
  migrate.rs              Shell 字面量导入与配置合并
tests/
  cli.rs
  sync.rs
  recovery.rs
```

按实际实现规模合并小模块，不为保持目录形状制造空抽象。平台后端和 shell 编码依赖窄接口，核心用例通过伪后端测试。

## 9. Shell 配置迁移

`import fish` 仅支持旧工具生成的 `set -gx KEY VALUE` 形式：

- 支持无引号、单引号和纯字面双引号值；双引号内只解码 Fish 实际支持的 `\"`、`\\`、`\$` 转义。
- 双引号内未转义的 `$` 可能触发变量或命令展开，必须拒绝并给出行号；不得执行展开或误存为字面值。
- `--skip-path` 仅跳过独立的 `fish_add_path` 行并逐行警告，PATH 需单独迁移；复合、管道或后台命令仍拒绝。
- 不 source 文件，不执行命令替换，不运行其中的 Fish 代码。
- 严格解析支持的转义格式；无法识别的行给出行号并拒绝静默忽略。
- 保留原文件不变，导入过程使用同一原子配置写入和锁。
- 首阶段只合并权威配置，由用户检查后运行 `envup sync`。
- 重复导入必须幂等，同名键的冲突策略必须在写入前明确展示。

`import bash` 和 `import zsh` 仅支持字面 `export KEY=VALUE`，允许无引号、单引号、双引号和行尾注释；变量或命令展开、shell 操作符、重定向及未引号包裹的模式语法必须拒绝。所有导入器共用配置合并、冲突检查、原子写入和锁。`--dry-run` 复用同一解析器，报告新增、未变化、冲突和跳过项，不创建目录、配置、状态或锁文件；实际导入仍在锁内重新检查冲突。JSON 不输出变量值。

`export` 默认以 TOML 导出普通明文、`sensitive` 和 `notes`；JSON 同样保留元数据，dotenv 只交换变量。三个格式都排除本地凭据、Profile 和状态。`--redacted` 去掉备注并遮盖显式或启发式识别出的敏感值，`--keys-only` 全部留空。导入拒绝模板。`--merge` 保留本地独有项并在普通值或显式元数据冲突时整批拒绝，`--merge --force` 也不得覆盖私密绑定。预览与导入共用同一计划，实际导入只更新配置，后续用 `sync` 清理旧键。

## 10. 实施阶段与验收

### M1：核心模型与持久化

- 配置和状态 schema、名称与值校验、脱敏。
- 原子替换、权限、锁、版本兼容与错误模型。
- 单元测试覆盖空值、Unicode、多行值、重复键、损坏 TOML 和未知版本。

### M2：用例与伪后端

- `set`、`unset`、`list`、`sync` 编排。
- 伪系统后端覆盖成功、缺失、漂移、部分失败、重试和崩溃恢复点。
- 并发 `set`/`unset` 不得丢更新，重复 `sync` 必须幂等。

### M3：macOS 与 Fish 垂直闭环

- Fish 启动、`set`、`unset`、`sync` 和隐藏 shell 协议。
- launchd 即时操作、LaunchAgent 安装和登录恢复。
- 真实入口验证配置、当前 Fish、新 Fish、launchd 和 GUI 新进程可见性。

### M4：Linux、Bash 与 Zsh

- systemd 用户管理器与 `environment.d` 同步。
- Bash、Zsh 包装函数和 shell 注入回归测试。
- 在支持的发行版验证即时状态、重新登录和 systemd 不可用时的失败路径。

### M5：Windows 与 PowerShell

- 注册表 API、系统广播和 PowerShell 包装函数。
- 验证长值、Unicode、空值、大小写冲突、删除和重新登录。
- 确认不使用 `setx`，并检查通知超时和部分应用不刷新环境的行为。

### M6：迁移、文档与发布准备

- `import fish`、`import bash`、`import zsh`、安装文档、故障恢复文档和示例。
- 三平台格式化、lint、测试和 release 构建。
- 复核 crates.io 名称、发布元数据与许可后再决定是否发布；发布需单独授权。

### M7：0.6.0 私密凭据与按需执行

- 隔离验证写入核对、轮换与删除中断、迁移后登录恢复、预览零写入、不可用时拒绝明文降级。
- 从实际子进程核对选择性继承、Profile 与显式映射冲突、输入字节、退出码和失败不启动。三格式回归覆盖旧配置、模板拒绝和本地绑定保护。
- 三平台真实验收分别记录 `native_credentials`、`secret_exec`、`credential_cleanup`。旧版日志、伪后端、交叉检查或仅记录缺口均不满足本版发布条件。

## 11. 测试与完成标准

自动化测试必须覆盖：

- `setup` 的自动/显式 shell 检测、首次安装、重复安装、已有配置保留、符号链接和非法标记块。
- `setup --dry-run` 不创建配置目录、锁文件、启动文件或平台副作用。
- `get` 的普通、脱敏、JSON、空值、缺失、多行和 reveal 精确输出；`exec` 的配置覆盖、陈旧键清理和子进程退出状态。
- 导入 dry-run 与实际导入共用解析结果，且不创建目录、配置、状态或锁文件；JSON 不泄露变量值。
- TOML 导出完整往返变量、Unicode、多行值、显示策略与备注；replace、merge、强制合并的计数、冲突和本地独有项保留。
- TOML replace 后 `sync` 清理旧平台键；备注单独更新不调用平台，普通值更新保留备注，清除与删除对称。
- `list --fail-on-issues` 的退出状态与 JSON 状态一致。
- `uninstall` 的 dry-run 零副作用、幂等、符号链接与已有内容保留、归属拒绝、部分失败重试和配置保留。
- shell 安装成功而平台同步失败时，报告部分完成并可通过 `sync` 恢复。
- 首次安装提示 `setup`，已有安装的集成漂移提示 `sync`。
- 配置往返、原子写入失败、权限保留和并发互斥。
- 设置、更新、幂等删除、手工配置删除后的陈旧值清理。
- 外部修改配置、当前环境或系统会话后的漂移检测。
- 每个目标独立失败以及失败后 `sync` 恢复。
- 各 shell 的引号、空白、Unicode、多行和命令替换注入样本。
- 敏感值不会出现在输出、错误和日志中。
- 测试使用临时 HOME/XDG/APPDATA、伪后端和伪外部命令，不触碰真实用户会话、系统凭据库或外部账户。

发布前必须从真实使用入口完成三平台验收：安装 shell 集成、设置、更新、删除、漂移修复、重新登录和新进程继承。仅单元测试、编译成功或单个平台通过不能视为跨平台目标完成。

日常检查命令：

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

## 12. 工具链与依赖策略

- `rust-toolchain.toml` 使用 `stable` 通道；初始化版本为 Rust `1.100.1`，即初始化时 rustup 提供的最新 stable，`rust-version` 记录该最低版本。
- 使用 Rust 2024 edition，提交 `Cargo.lock` 以保证应用依赖可复现。
- 优先使用标准库，避免为简单逻辑引入运行时或异步框架。
- 依赖清单以 `Cargo.toml` 为准。0.6.0 使用 keyring、平台凭据元数据接口、rpassword、getrandom、zeroize 和 time；应用层沿用同步 I/O。
- 每个依赖在引入时通过 `cargo add` 获取当时最新稳定兼容版本，不使用 `*` 或未经核实的版本号。
- 升级 Rust 或依赖属于独立变更，需要重新运行受影响测试，不在功能改动中夹带批量升级。

## 13. 开发与发布流程资产

- 项目内部技能位于 `.agents/skills/`。`development` 负责开发到可提交状态，不自动进入发布；`release` 负责版本、CI、三平台证据、crates.io、Tap 和续跑。目录名、`SKILL.md` 的 `name` 与评测的 `skill_name` 一致。两者均设置 `metadata.internal: "true"`，公共安装工具默认只发现 `skills/envup/SKILL.md`。
- `.agents/skills/release/scripts/release.py` 提供只读 `preflight`、`show`、`check` 和显式状态记录入口。状态与证据文件必须位于仓库外，文件权限为 `0600`，摘要输出不包含证据路径或日志正文。
- 发布阶段依次为本地门禁、唯一 CI run、三平台 artifact 与真实回归、crates 发布与官方安装、Tap 推送与远端安装、发布记录。首次登记各平台二进制时从已绑定的 run 重新下载并比对 SHA-256，须在产物过期前完成。阶段跳跃、源码漂移、artifact 错配、清理未完成、证据哈希变化和 crate 发布后的前序重写均应失败。
- 三平台结果必须明确 `source_sha`、`artifact_sha256`、`regression_ok`、`cleanup_ok`、`coverage` 和 `gaps`；Windows 额外明确临时 `.cmd` 进程适配，不能描述为桌面 ShellExecute/GUI 验收。
- `windows-regression.ps1` 与 `windows-cleanup.ps1` 是后续 Windows 发布的版本化入口。CI 只解析其语法，不把解析结果记为 PowerShell 5.1 或真实注册表回归。
- 在仓库根目录运行 `python3 -m unittest discover -s .agents/skills/release/scripts/tests -p 'test_*.py'` 和 `python3 .agents/skills/release/scripts/release.py preflight --tool git --tool gh` 检查流程资产。CI 另行验证公共技能的默认发现与通用安装。
- 开发与发布技能分别维护 `evals/evals.json`，覆盖正常路径、拒绝路径和恢复路径。技能行为改动尽量用独立会话对照旧技能或无技能结果；没有对照时只报告静态改进，不宣称行为提升。
