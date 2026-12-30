# envup 实施计划

更新时间：2026-12-30

当前状态：核心功能、三平台后端、迁移、CI 与发布元数据已实现；0.5.0 已发布到 crates.io 和 Homebrew Tap。0.5.0 新增通用 envup Agent Skill 与零写入、无值的 `status [KEY] [--json]`；公共 Skill 的默认发现与通用安装已在 CI 验收，内部发布技能不进入公共发现。发布源码提交 `1277e73` 对应 CI run `52048017822`，Skill 以及 macOS 26 arm64、Ubuntu 22.04、Windows 的格式、Clippy、测试、release 构建和产物上传全部通过；macOS 本机 144 项测试、格式、Clippy 与 release 构建也通过。此前 macOS 15 任务两次未分配 runner，macOS 14 已于 2026-11-02 退役，相关候选 run 均未作为发布依据；最终 macOS 26 arm64 任务实际执行并通过架构断言。

WindowsTest1787 已在 PowerShell 5.1 下核验同一 CI artifact SHA-256 `20abd835ce96c28f9cc4aa5fde5cb75868f291ee5051fdcbb9147f9e7eb31fe4`，复用上一轮成功的临时 `.cmd` 转发与补全 completer 适配，执行同一 CI exe。真实回归覆盖三种版本调用、`status` 零写入、单键与无值输出、`TabExpansion2` 补全、注册表、当前进程、TOML、备注、空值、脱敏、列表和重复 sync，输出 `WINDOWS_REGRESSION_OK` 与 `REMOTE_CLEANUP_OK`；默认 envup 配置、注册表测试键和上传目录均无残留，未将其记为桌面交互 ShellExecute 验收。crates.io 官方索引全新 `CARGO_HOME` 安装、API checksum 与静态源包 SHA-256 `c07a78f99133520a84c64976ea85907129ba138633441d9c49fa681336e58f56` 核对通过；Tap 提交 `3466515` 已推送，卸载本机 Homebrew 包后执行远端 formula 的实际源码安装、`brew test`、版本与 `status --help` 检查通过；livecheck 在提交前已显示 `0.5.0 ==> 0.5.0`。

Linux 最终回归在 Ubuntu 22.04 x86_64 完成，139 项测试、并发 20/20、真实并发探针 17/17、systemd 456/456 和清理 21/21 全部通过且无残留；这些结果不替代完整注销重登周期。

2026-12-30 的工程流程改进不改变已发布的 0.5.0 crate。内部新增开发与发布技能、仓库外发布状态台账、三平台 artifact/源码绑定、证据哈希校验和版本化 Windows PowerShell 5.1 回归脚本；后续发布默认要求三平台真实回归与清理证据，同一源码和同一 CI artifact 的可追溯结果可以复用，旧提交或本地另行构建不能替代。完整注销重登与桌面 ShellExecute/GUI 仍须作为独立覆盖或明确缺口记录，涉及这些路径的变更不得跳过对应专项验收。本轮只验证流程资产，不执行真实发布或三平台真实写入。

0.4.1 的历史发布中，新增 `get` 变量名动态 Tab 补全与 `version` 子命令，并保留 `--version`、`-V`。补全仅提供 `config.toml` 的受管键名，不输出值或备注，配置缺失或无效时安静返回空变量候选且不写配置或平台会话。发布源码提交 `be98004` 对应 CI run `51919023808`，三平台格式、Clippy、测试、release 构建及产物上传全部通过；macOS 本机格式、Clippy、全部测试、release 构建、crate 打包及 release 二进制版本与补全验收通过。首轮 CI 暴露 Bash 5 测试驱动未传当前词的问题，修正后重新执行完整门禁并全绿，旧 run 未作为发布依据。

WindowsTest1787 已在 PowerShell 5.1 下核验同一 CI artifact SHA-256 `0bcdae118641ee9ff57e5df972d260c67a851f889cca56ee75504ef40f4971ff`，使用临时 `.cmd` 转发同一 CI exe，并将该受限环境中的补全 completer 路径适配到同一 `.cmd`，完成三种版本调用、真实 `TabExpansion2` 补全、注册表、当前进程、TOML、备注、空值、脱敏、列表与重复 sync 回归并清理；未将其记为桌面交互 ShellExecute 验收。crates.io 官方索引全新 `CARGO_HOME` 安装、API checksum 与静态源包 SHA-256 `7b576673eced529733153a0213ae9920a16674cedea5ace40fedbc84923f4c8d` 核对通过；Tap 提交 `105399b` 已推送，远端 formula 的实际源码重装、`brew test`、livecheck、版本与 `get` 补全检查通过。

0.2.0 的 `setup` 简化安装流程已通过自动化、三平台 CI、官方索引全新安装与 macOS 隔离端到端验收，Windows/Linux 真实入口已在 WindowsTest1787 和 dev:gerrit 验收并清理。本轮 Linux 隔离自动化验收已于 2026-12-25 在 Ubuntu 22.04 x86_64、Rust 1.100.1 下完成，114 项测试、Clippy、格式检查和 release 构建通过，systemd 测试使用伪 systemctl。Linux systemd 真实用户会话验收未完成，三平台真实注销重登周期未单独执行。

## 1. 项目定位

envup 是一个本地、跨平台的用户环境变量同步工具。它用一份持久配置管理目标状态，并将变更同步到当前 shell 和操作系统用户会话。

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
- 不做云端同步、密钥托管或加密 secrets 服务。
- 不提供 PATH 拼接、去重等特殊操作；PATH 仅作为普通变量处理。
- 未经用户运行 `setup`、显式求值 `init` 或自行编辑配置，不修改 shell 启动文件。

## 2. 命令设计

| 命令 | 行为 |
| --- | --- |
| `envup set KEY VALUE [--note TEXT]` | 写入持久配置并同步系统会话；通过 shell 集成更新当前 shell；省略备注时保留原备注 |
| `envup set KEY --stdin [--note TEXT]` | 从标准输入读取单个值，避免敏感值出现在命令参数中 |
| `envup set KEY --note TEXT` | 只更新已有变量的备注，不重写变量值或平台会话；空备注清除 |
| `envup unset KEY` | 从配置、当前 shell 和系统会话删除；同时删除显示策略和备注；操作幂等，无需 `--force` |
| `envup get KEY [--json] [--reveal]` | 从权威配置读取单键；默认脱敏，`--reveal` 输出无附加换行的原始值 |
| `envup status [KEY] [--json]` | 零写入查询配置、当前进程、平台会话、集成和恢复状态；不输出值或备注，不创建目录或锁文件；指定键时 `issues` 只覆盖该键及全局集成/恢复状态 |
| `envup exec -- COMMAND [ARGS...]` | 用权威配置覆盖子进程环境并清理陈旧受管键，不写父 shell 或平台状态 |
| `envup list [--issues] [--json] [--fail-on-issues]` | 列出受管变量一致性；`--fail-on-issues` 在发现问题时返回 3 |
| `envup setup` | 检测 shell，安装启动集成并执行首次平台同步；重复执行幂等 |
| `envup setup --shell SHELL` | 显式选择 Fish、Bash、Zsh 或 PowerShell，覆盖 `$SHELL` 检测 |
| `envup setup --dry-run` | 展示启动文件和平台操作，不创建目录、锁文件或任何集成 |
| `envup sync` | 以配置为目标状态重放同步，安装或修复平台集成，并清理已知的陈旧变量 |
| `envup init SHELL` | 高级入口：输出 shell 集成代码，不写文件；从主命令帮助隐藏 |
| `envup import fish [--skip-path] [--dry-run] [--json] PATH` | 从旧 Fish 环境文件导入持久配置；不执行或 source 原文件；`--skip-path` 显式跳过独立 PATH 操作并逐行警告 |
| `envup import bash [--dry-run] [--json] PATH` / `envup import zsh [--dry-run] [--json] PATH` | 从 Bash/Zsh 文件导入字面 `export KEY=VALUE`；不执行或 source 原文件 |
| `envup export` | 将完整权威配置以 TOML 写到标准输出，包含原始值、显示策略和备注，不包含运行状态 |
| `envup import toml [--merge] [--force] [--dry-run] [--json] PATH` | 默认完整替换权威配置；`--merge` 保留本地独有项并拒绝冲突，`--merge --force` 覆盖冲突；只写配置，之后运行 `sync` |
| `envup uninstall [--shell SHELL] [--dry-run]` | 移除 envup 拥有的 Shell/平台集成并清除受管会话变量，保留 `config.toml`，失败后幂等重试 |

首版只保留上述命令和必要的全局 `--help`、`--version`。交互式 TUI、远程同步、profile 切换和插件系统不在首版范围内。

### 命令语义

- 变量名统一校验为 `[A-Za-z_][A-Za-z0-9_]*`，避免 shell、`=` 和平台 API 的注入或兼容问题。
- 空字符串是合法值，与未设置严格区分；NUL 不可作为名称或值的内容。
- `set --stdin` 与位置参数 `VALUE` 互斥；标准输入只移除末尾一个换行，其他内容按原值处理。
- `set KEY --note TEXT` 只修改已有变量的用户备注，不要求重复提供变量值，不写平台会话；普通值更新省略 `--note` 时保留备注，空备注清除，`unset` 删除备注。
- `unset` 可以清除配置已经不存在、但状态记录或系统会话中仍存在的变量。
- 直接调用二进制无法修改父 shell。没有 shell 包装时，其余目标仍执行，并明确提示当前 shell 未更新。
- `list` 默认表格只展示脱敏目标值和用户备注；正常时不重复显示所有目标的 `ok`，存在异常或指定 `--issues` 时展开 `SHELL`、`SESSION` 和同步诊断。`--json` 始终包含完整状态并使用带版本的 schema，`--fail-on-issues` 发现问题时返回 3。
- `get` 只读取权威配置；空值与缺失严格区分，默认脱敏，`--reveal` 不附加换行且必须显式指定。
- `exec` 只修改子进程环境，配置覆盖继承值并清除已不受管的旧键；命令参数按操作系统参数传递，不经过 shell 拼接，子进程退出状态返回调用者。
- `get --json`、`status --json`、`list --json` 和导入 dry-run JSON 提供稳定机器错误码，警告进入结构化 `warnings`，不混入表格。
- `status` 使用无值 schema，区分 `process` 与平台 `session`；已有锁在整个观察期间持有共享读锁，无锁时在平台读取后再次检查并在必要时加锁重读，不创建任何存储文件。诊断详情仍由 `list` 提供，配置与状态解析错误只报告路径、字节位置和 schema 提示，不回显标量内容。

### Agent 使用优化

1. 第一阶段提供 `status [KEY] --json`，用零写入、无值的单键状态替代初检中的环境转储和全量列表。
2. 第二阶段评估 `setup`、`set`、`unset`、`sync --json` 的逐目标结构化结果，明确保存、应用、进程可见性和重启要求。
3. 后续按真实需求评估无回显秘密输入；不为了让 Agent 少一步而自动扩大 setup 或平台写入授权。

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
API_TOKEN = "replace-with-a-real-value"

[sensitive]
API_TOKEN = true

[notes]
EDITOR = "默认编辑器"
```

- `variables` 是目标环境变量的唯一权威来源。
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

### 派生文件

- macOS：`~/Library/LaunchAgents/com.zhimingcool.envup.plist`。
- Linux：`~/.config/environment.d/60-envup.conf`。
- Windows：`HKCU\Environment` 中的受管值。

这些文件和平台会话值全部由 envup 生成或更新，可依据配置重建，不能成为独立配置入口。

## 4. 同步与失败恢复

一次变更按以下顺序执行：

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
- 在 `set`、`unset`、`sync` 成功后更新父 shell。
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
- `set --stdin` 是敏感值的推荐输入方式；普通参数方式仍需在文档中提示 shell 历史和进程列表风险。

## 8. 建议代码结构

```text
src/
  main.rs                 入口与顶层错误输出
  cli.rs                  clap 命令定义
  app.rs                  set/unset/list/sync 用例编排
  config.rs               配置、状态、校验和原子持久化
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
  migrate.rs              受限 Fish 配置导入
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

`export` 输出完整权威 TOML，包含原始变量值、`sensitive` 和 `notes`，明确属于敏感导出，不做脱敏。`import toml` 默认替换整份权威配置；`--merge` 保留本地独有项并在变量值或显式元数据冲突时整批拒绝，`--merge --force` 才覆盖冲突。导入文件省略的备注和显示策略在合并时保留。dry-run 与实际导入共用替换或合并计划，报告新增、修改、删除、未变化和冲突但不输出变量值。实际导入保留 `state.toml`，后续 `sync` 依据旧管理键与新配置的并集清理被删除的平台值。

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
- 测试使用临时 HOME/XDG/APPDATA、伪后端和伪外部命令，不触碰真实用户会话。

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
- 实际依赖包括 clap、clap_complete、serde、serde_json、toml、thiserror、tempfile、directories、unicode-width 和 Windows 平台的 windows-sys；只有实际实现需要时才引入。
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
