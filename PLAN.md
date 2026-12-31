# envup 实施计划

当前开发版本为 **1.0.0，未发布**。0.6.0 已发布至 [crates.io](https://crates.io/crates/envup/0.6.0) 和 [Homebrew Tap](https://github.com/Norman-pong/homebrew-tap/commit/aba7f5aa20038ea8e6f73419322908686a12b36d)。以下历史记录只证明对应版本的验收结果。

### 1.0.0 版本边界

- 单一 Rust CLI 同时服务人类和可信本地 Agent。提供全局变量、共享环境、项目覆盖、登录记录、独立凭据、显式注入、按资源授权、操作审计与本地迁移。两个项目的例子见[交接与验收](docs/codex-handoff.md)。
- 这是破坏性变更。`profile` 改为 `env`，`exec --env` 选择环境，单次明文覆盖改用 `--set`。绑定只定义名称映射。`audit` 默认查活动记录，检查风险用 `audit --issues`。普通导入默认合并，覆盖须明确选择。保留版本 1 的配置容器，旧配置中的 `profiles` 可读，新字段写入后不能保证旧二进制可用。先备份并统一 CLI 和 shell 集成版本。
- 将原 0.7 开发范围直接收敛为 1.0.0 候选。稳定边界包括显式选择与按项目授权、普通和加密迁移契约、失败可恢复及本地审计。跨项目自动轮换、应用专属适配、独立权限域及 MCP/SDK 均未排期。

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

人类可以直接管理普通变量，无需创建项目。同一本地用户可定义共享环境，项目只记录差异。Agent 每次按需申请具体资源，项目自己处理用户初始化、登录与业务校验。

| 对象 | 权威来源 | 交付与作用范围 |
| --- | --- | --- |
| 全局普通变量 | `config.toml` 中的 `variables` | 当前集成 shell 与平台用户会话，支持 `sync` 重试 |
| 共享环境和项目 | `environments` 中的 `ENV` 与 `ENV/PROJECT` | 只传给本次子进程，项目覆盖同类环境定义 |
| 凭据和映射 | 配置保存别名、引用、限制和绑定，原文由系统凭据库或外部提供方保存 | 每次显式请求，登录记录可交付配对字段 |
| 本机会话共享 | `shares` 记录用户逐键确认的别名与目标平台 | 集成 Shell 和平台会话，其他同用户程序可读取，无项目隔离。默认关闭，导出不携带 |
| 本机授权 | `grants` 中的资源、环境、项目和 Agent 完整组合 | 只控制声明了 Agent 的新请求，迁移后重新授予 |
| 恢复与追溯 | `state.toml` 和 `audit.jsonl` | 记录待清理对象及本机操作，不随配置迁移 |

本地配置规模小，变更可在文件锁内完成校验和原子替换。TOML 与追加式日志足以处理现有关系。系统凭据库无法与单文件配置共同提交，因此保留写前登记、回读校验、切换引用及重试清理。此阶段无需 SQLite、常驻服务、云端同步或插件平台。

### 信任边界

- 默认信任本机用户与 Agent。显式选择、精确授权和最小交付减少误用与跨项目污染。同一系统用户可以绕过 CLI，自报身份不能证明实际调用者。需要抵御恶意进程时须另建权限边界。
- 不随目录切换自动加载，不替项目创建账号或托管远端登录。只观察本地配置、实际命令调用与子进程退出，不推断业务成功。已经交付的值和会话需由应用撤销或重启。
- 不管理其他用户和系统级环境。PATH 作为普通变量处理。仅在显式安装或修复集成时写入相应文件。

## 2. 命令设计

| 命令 | 行为 |
| --- | --- |
| `envup set KEY VALUE [--note TEXT]` | 写入持久配置并同步系统会话；通过 shell 集成更新当前 shell；省略备注时保留原备注 |
| `envup set KEY --stdin [--note TEXT]` | 从标准输入读取普通值，仍会明文持久化并同步到用户会话 |
| `envup set KEY --note TEXT` | 只更新已有变量的备注，不重写变量值或平台会话；空备注清除 |
| `envup unset KEY` | 从配置、当前 shell 和系统会话删除；同时删除显示策略和备注；操作幂等，无需 `--force` |
| `envup get KEY [--json] [--reveal]` | 从权威配置读取单键；默认脱敏，`--reveal` 输出无附加换行的原始值 |
| `envup status [KEY] [--json]` | 无值总览普通变量、凭据和环境或项目定义。按键查询返回各作用域的同名定义，不读凭据库，不输出备注或引用路径，不创建文件。单键 `issues` 只覆盖该键及全局集成、恢复和清理状态 |
| `envup set/get/unset/list … --env ENV [--project P]` | 只操作选定的普通变量。读取含继承值，删除只移除本层定义，备注仅支持全局 |
| `envup secret set KEY [--username NAME] [--env ENV] [--manual]` | 隐藏输入，`--confirm` 二次核对，`--stdin` 读受保护管道，`--generate` 直接保存随机 24 字符值。三选一。用户名参数对命令行可见，密码不能作为参数 |
| `envup secret share KEY [--dry-run]` / `envup secret unshare KEY [--dry-run]` | 仅无环境及到期限制的本机非手动单值凭据可共享。交互重输键名，Windows 另确认持久明文。撤销保留凭据，轮换更新会话，删除同步清除 |
| `envup secret get/copy KEY [--username]` | 私有交互终端重输名称确认意图。默认选择密码，剪贴板须自行清除 |
| `envup grant/revoke KEY --env ENV --project P --agent NAME` / `envup grants` | 授予、撤销或查看本地授权。手动凭据禁止授权和进程注入 |
| `envup secret link KEY REFERENCE` | 登记只读外部引用，不在登记时取值 |
| `envup secret list` / `envup secret status [KEY]` | 离线列表或可用性查询，可用 `--json`；显示名称、类型、可用环境、策略、提供方、状态、日期和清理提示 |
| `envup secret migrate KEY [--dry-run]` | 将普通变量迁移到系统凭据库，核对后清理明文与会话 |
| `envup secret unset KEY` / `envup secret cleanup` | 删除本地凭据或解除外部引用；重试未完成的凭据清理 |
| `envup exec [OPTIONS] -- COMMAND [ARGS...]` | 高级入口，一次性向指定子进程交付资源或使用项目授权。已共享资源供正常启动的应用继承，无需包装启动命令 |
| `envup env create/list/show/set/bind/unset/delete` | 管理显式选择的普通值与私密别名映射，不自动按目录切换 |
| `envup diff LEFT RIGHT [--json]` | 比较两组目标，只显示名称、不同或缺失侧 |
| `envup check [KEYS...] [--secret KEY] [--env ENV/PROJECT] [--json]` | 检查配置依赖与凭据元数据；缺失、过期或未确认时退出 3 |
| `envup audit [--agent NAME] [--resource KEY] [--action NAME] [--since 7d] [--json]` | 查询本机活动，默认最近 100 条事件 |
| `envup audit --issues [--json] [--fail-on-issues]` | 检查潜在明文、到期提醒和待清理状态；指定失败选项时有发现退出 3 |
| `envup list [--issues] [--json] [--fail-on-issues]` | 列出受管变量一致性；`--fail-on-issues` 在发现问题时返回 3 |
| `envup setup` | 检测 shell，安装启动集成并执行首次平台同步；重复执行幂等 |
| `envup setup --shell SHELL` | 显式选择 Fish、Bash、Zsh 或 PowerShell，覆盖 `$SHELL` 检测 |
| `envup setup --dry-run` | 展示启动文件和平台操作，不创建目录、锁文件或任何集成 |
| `envup sync` | 以配置为目标状态重放同步，安装或修复平台集成，并清理已知的陈旧变量 |
| `envup sync --dry-run [--json]` | 预览写入和删除的键名与集成计划，不执行平台操作 |
| `envup init SHELL` | 高级入口：输出 shell 集成代码，不写文件；从主命令帮助隐藏 |
| `envup import fish [--skip-path] [--dry-run] [--json] PATH` | 从旧 Fish 环境文件导入持久配置；不执行或 source 原文件；`--skip-path` 显式跳过独立 PATH 操作并逐行警告 |
| `envup import bash [--dry-run] [--json] PATH` / `envup import zsh [--dry-run] [--json] PATH` | 从 Bash/Zsh 文件导入字面 `export KEY=VALUE`；不执行或 source 原文件 |
| `envup export [--output NEW_FILE] [--format FORMAT] [--redacted 或 --keys-only]` | 默认明文导出普通变量；支持 TOML、JSON、dotenv 和不可恢复的模板 |
| `envup import FORMAT [--merge --force 或 --replace] [--dry-run] [--json] PATH` | 默认合并，冲突停止。明确选择替换时只替换全局普通数据 |
| `envup secret export NEW_FILE` / `envup secret import PATH [--dry-run] [--replace] [--json]` | 独立口令加密备份和恢复，默认拒绝同名凭据冲突 |
| `envup template NAME` | 输出 docker、github、openai、postgres、ssh 中指定的空值样例 |
| `envup uninstall [--shell SHELL] [--dry-run]` | 移除 envup 拥有的 Shell/平台集成并清除受管会话变量，保留 `config.toml`，失败后幂等重试 |

交互式 TUI、远程同步、隐式环境切换和插件系统不在本版范围内。

### 命令语义

- 变量名统一校验为 `[A-Za-z_][A-Za-z0-9_]*`，避免 shell、`=` 和平台 API 的注入或兼容问题。
- 空字符串是合法值，与未设置严格区分；NUL 不可作为名称或值的内容。
- `set --stdin` 与位置参数 `VALUE` 互斥；标准输入只移除末尾一个换行，其他内容按原值处理。
- `set KEY --note TEXT` 只修改已有变量的用户备注，不要求重复提供变量值，不写平台会话；普通值更新省略 `--note` 时保留备注，空备注清除，`unset` 删除备注。
- `unset` 可以清除配置已经不存在、但状态记录或系统会话中仍存在的变量。
- 直接调用二进制无法修改父 shell。没有 shell 包装时，其余目标仍执行，并明确提示当前 shell 未更新。
- `list` 默认表格只展示脱敏目标值和用户备注；正常时不重复显示所有目标的 `ok`，存在异常或指定 `--issues` 时展开 `SHELL`、`SESSION` 和同步诊断。`--json` 始终包含完整状态并使用带版本的 schema，`--fail-on-issues` 发现问题时返回 3。
- `get` 只读取权威配置；空值与缺失严格区分，默认脱敏，`--reveal` 不附加换行且必须显式指定。
- `exec` 继承父环境时应用全局普通值，移除陈旧受管键和所有未选中的已注册凭据名，包含会话共享键。显式选密重新从凭据库取值。预览用 `inherit_registered_credentials=false` 标明规则，`filtered_shared` 只列继承模式下将过滤的共享名。`--clean` 或 `--env` 从空环境开始，可用 `--keep` 指定保留的继承值，不能保留凭据名。`--only` 选择全局普通值，环境、项目与 `--set` 依次覆盖。`--require` 检查最终目标名称。
- 只有 `--secret [TARGET=]SOURCE`、`--stdin-from SOURCE` 和 `--use TARGET` 会为子进程取凭据；同一来源只取一次。`--prompt TARGET` 隐藏输入且不保存。目标冲突、缺失、过期或取值失败时不启动子进程。`--dry-run [--json]` 不取值、不提示、不启动。命令参数按操作系统参数传递，保留子进程退出状态。
- `get --json`、`status --json`、`list --json` 和导入 dry-run JSON 提供稳定机器错误码，警告进入结构化 `warnings`，不混入表格。
- `status` 的 schema 1 以 `key` 和 `scope` 标识定义，`config` 表示注册情况，`storage` 表示存储，`delivery` 区分全局、私有、共享、按需和未管理。`process` 和 `session` 分别观察当前进程和平台会话，私有键无副本为 `cleared`，按需定义为 `n/a`。`pending` 仅比较会话目标和受管记录，凭据待清理单列 `credential_cleanup_pending`。
- `status` 发现已有锁时，在整个观察期间持有共享读锁，无锁时在平台读取后再次检查并在必要时加锁重读，不创建任何存储文件。诊断详情仍由 `list` 提供，配置与状态解析错误只报告路径、字节位置和 schema 提示，不回显标量内容。

### Agent 的凭据使用

声明 `--agent` 时必须指定环境和项目。`--use` 优先解析项目映射、环境映射，最后匹配注册名称。声明身份后的所有进程交付入口都检查最终资源的限制、到期状态和精确授权。启动前再次检查配置，出现变更时停止交付。独立令牌用不同资源名，项目可以映射到同一个应用变量名。`--use` 对登录记录产生 `TARGET_USERNAME` 和 `TARGET_PASSWORD`，直接映射与 stdin 只给密码。

人类可通过 `status --json`、`secret list --json`、`env show` 和 `exec --dry-run --json` 做无值核对。`--manual` 限制子进程使用，允许交互确认查看、复制和显式加密备份。交互确认不提供系统身份认证。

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

- `variables` 是普通同步变量的唯一权威来源。`secrets` 保存登录类型、环境限制、手动策略、 `native:<32 位小写十六进制 ID>`、`op://vault/item/field` 或 `bw://UUID` 引用与可选非秘密备注、过期和轮换日期。`environments` 保存局部普通值及目标到私密名称的映射。登录记录的用户名和密码共同存入系统库。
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
4. 原子写入目标，并在操作系统写入前登记待恢复的键。删除时先登记清理范围再移除配置，避免中断后失去键名。
5. 更新操作系统用户会话和必要的派生集成文件。
6. 目标成功后更新运行状态。直接执行与登录恢复保留尚待集成 shell 清理的键，登录恢复也不消除待修复的集成状态。
7. shell 包装函数仅在核心命令整体成功时应用返回的当前 shell 变更。

环境写入不是分布式事务，不承诺跨目标自动回滚：

- 任一目标失败，命令返回非零，并按目标列出成功、失败和未执行项。
- 已经成功的目标保留，不通过可能再次失败的反向操作制造更多漂移。
- 部分失败时保留恢复所需状态，提示用户运行 `envup sync`。
- 人类可读信息写标准输出，诊断写标准错误；供 shell 求值的隐藏协议与人类输出严格分离。
- 错误信息不得回显敏感值，外部命令错误需脱敏后保留退出状态和目标信息。

`sync` 必须可重复执行，重复执行不得重复安装 LaunchAgent、扩大文件、追加重复配置或改变已一致变量的值。

私密写入先登记清理 ID，再写系统凭据库并回读核对，最后切换绑定并删除旧条目。失败时保留可恢复记录，使用 `secret cleanup` 重试。迁移在确认新凭据后移除原明文、备注和显示策略，清理平台与集成 Shell。直接执行时保留待清键，登录恢复不能提前消费交互式 Shell 的清理任务。`sync` 和登录恢复只取本机明确共享的值。当前 Shell 启动时也只读取共享凭据。`status` 的 `present` 只说明有值，实际同步另做回读核验。已运行进程、历史和备份可能仍有原值，应轮换。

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
- 登录恢复由 LaunchAgent 调用内部恢复入口，并固定配置目录的绝对路径。非默认目录单独使用 `com.zhimingcool.envup.custom`，拒绝替换其他目录的服务。默认和自定义服务仍共享会话变量，不能用来隔离同名全局键。
- 安装与更新：校验已有服务归属，使用当前 launchd bootstrap/bootout 语义，避免重复加载。
- 外部命令设置超时，标准输出和标准错误按敏感信息规则处理。

### Linux

- 即时读取：`systemctl --user show-environment`。
- 即时设置与删除：`systemctl --user set-environment`、`systemctl --user unset-environment`。
- 普通值由 `environment.d` 恢复。存在共享时另安装 `systemd/user/envup-session.service`，用户管理器启动时调用 `__restore`。服务文件只含路径和命令。若凭据库尚未解锁，解锁后运行 `sync`。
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
- `--expires YYYY-MM-DD` 从该 UTC 日期起阻止使用，提前七天提醒；`--rotate-after DAYS` 只提醒。`get --reveal`、普通导出、补全与无值检查不解析私密值。分享允许同用户程序获得原文，macOS 的 `launchctl setenv` 参数短暂可见，Windows `HKCU\Environment` 持久化明文。

`audit.jsonl` 按请求标识关联开始与结果。覆盖全局与局部增删查、权限和凭据变更、人工取用、实际导入导出、同步与进程执行。日志区分声明身份与授权对象。省略值、命令行参数、凭据路径和口令。实际操作前写入失败会阻止操作，结果写入失败会警告，此时需回查。记录 shell 更新载荷已生成不等于父进程已应用。日志不防本机篡改，无法覆盖外部直读和交付后的使用。

## 8. 代码结构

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
  scope.rs                作用域继承、局部变量与授权
  profile.rs              环境定义、映射和差异
  audit.rs                操作事件记录与查询
  transfer.rs             私密备份、冲突计划、恢复与清理
  inspection.rs           检查、风险扫描和同步预览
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

## 9. 本地数据与 Shell 配置迁移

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

普通 `export` 默认输出 TOML，JSON 同样保留全局值、显示策略、备注和环境与项目的普通定义。dotenv 只含全局变量。普通文件可能包含误存的敏感明文，导出前应核对。`--redacted` 和 `--keys-only` 是不可恢复的全局模板。`--output` 与加密备份仅允许写入新文件。

`import` 默认合并并拒绝冲突，`--merge --force` 只覆盖普通冲突，`--replace` 只替换全局普通数据，局部环境继续按合并规则检查。普通文件不得带入私密引用、映射或授权。导入不应用系统会话，需另行预览并执行 `sync`。

显式 `secret export` 用 age 口令加密原生凭据、成对登录字段、策略、外部引用和作用域映射。外部提供方原文不读取。使用独立的至少 12 字符口令，默认隐藏输入，受保护管道用 `--passphrase-stdin`。归档上限 32 MiB。排除系统库标识、本机授权、活动日志和运行状态。

`secret import --dry-run` 解密后显示资源名、映射、冲突和授权影响，不接触系统凭据库。`--replace` 要求先撤回本机共享，再替换同名资源并清空相关授权，已有不同映射仍须手动处理。锁内重新校验，登记清理对象，逐项写入新 ID 并回读，单次切换配置后删除旧项。中断时 `secret cleanup` 对照当前引用清理。普通与私密两次导入分别提交，目的端复核后重新授权。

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

### M8：1.0.0 人类与 Agent 共用及本地迁移

- 以两个独立项目验证普通值继承与覆盖、共享账号、各自令牌、拒绝跨环境使用、单独撤权、命令退出码和日志脱敏。
- 隔离验证普通和加密迁移的预览、冲突、不覆盖、损坏、部分失败、恢复与本地重新授权。
- 发布前须从同一次 CI 的候选产物完成三平台系统凭据与会话回归、跨平台迁移、隔离的真实剪贴板及 PowerShell 集成验收。macOS 还需验证重载 LaunchAgent 读取正确配置。记录每项实测与缺口，按发布技能检查候选台账。测试替身和交叉检查不能替代。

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
- 依赖清单以 `Cargo.toml` 为准。1.0.0 使用 age、keyring、平台凭据元数据接口、rpassword、getrandom、zeroize 和 time；应用层沿用同步 I/O。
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
