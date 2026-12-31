# envup 1.0.0 交接与验收

当前为未发布候选版。架构、版本边界及历史发布证据见 [PLAN.md](../PLAN.md)。完整选项见 [README.md](../README.md)。以下示例使用虚构名称，实际执行 `secret set` 会写入当前用户的系统凭据库。自动化使用隔离后端。

## 日常使用

先用 `envup status` 看无值总览。用 `envup status API_TOKEN --json` 按名称查询时，按 `key` 和 `scope` 查看同名资源的不同定义。私有凭据注册后显示 `present`，进程和会话中无同名副本显示 `cleared`。实际凭据可用性另用 `envup secret status API_TOKEN` 核对。

已完成共享时，直接打开桌面程序或执行原命令。高级入口 `envup exec` 只向子进程交付显式选中的凭据，包含已共享的键。用 `envup exec --dry-run --json -- program` 查看会过滤的共享名。项目模式从空环境开始，Agent 使用映射仍需对应项目授权。

## 两个项目共用一个测试账号

目标是在 `dev` 维护一条测试登录记录。项目 A 和 B 复用账号，分别以自己的 Token 运行测试。人类依然可以直接使用 `set/get/unset/list/sync` 管理全局变量。

```sh
envup set LOG_LEVEL debug --env dev
envup set PORT 4100 --env dev --project A
envup set PORT 4200 --env dev --project B
envup secret set TEST_ACCOUNT --username test --env dev --confirm
envup secret set A_TOKEN --env dev --confirm
envup secret set B_TOKEN --env dev --confirm
envup env bind dev ACCOUNT TEST_ACCOUNT
envup env bind dev/A API_KEY A_TOKEN
envup env bind dev/B API_KEY B_TOKEN
envup grant TEST_ACCOUNT --env dev --project A --agent alice
envup grant A_TOKEN --env dev --project A --agent alice
envup grant TEST_ACCOUNT --env dev --project B --agent bob
envup grant B_TOKEN --env dev --project B --agent bob
```

`--confirm` 由人类隐藏输入两次。需要本地随机密码时用 `--generate` 代替。用户名参数在命令行可见。高风险资源可加 `--manual` 禁止注入。`secret get` 和 `secret copy` 只允许交互确认，复制后请自行清理剪贴板。

下列程序名代表各项目自己的受信任入口。先检查目标和权限，再去掉预览选项。初始化账号不需要 API 令牌，运行只依赖令牌的测试也不应收到账号密码。

```sh
envup env show dev --json
envup env show dev/A --json
envup grants --json
envup exec --env dev --project A --agent alice --use ACCOUNT --dry-run --json -- ./init-test-user
envup exec --env dev --project B --agent bob --use ACCOUNT --dry-run --json -- ./init-test-user
envup exec --env dev --project A --agent alice --use API_KEY --dry-run --json -- ./run-tests
```

| 核对项 | 验收依据 |
| --- | --- |
| 普通变量 | A、B 继承相同的 `LOG_LEVEL`，端口各自覆盖。全局会话不变 |
| 账号 | 两个初始化程序按需收到 `ACCOUNT_USERNAME` 和 `ACCOUNT_PASSWORD`。项目自行确认同名账号归属及更新权限，分别验证登录 |
| 专属 Token | A 请求 `API_KEY` 对应 `A_TOKEN`。A 声明身份后直接请求 `B_TOKEN` 应在取值前失败 |
| 撤权 | `envup revoke TEST_ACCOUNT --env dev --project A --agent alice` 阻止 A 的新请求。B 仍可用。已有进程和登录会话须另行处理 |
| 追溯 | `envup audit --resource TEST_ACCOUNT --since 7d --json` 查看操作和子进程退出码。`envup audit --issues --json` 查明文风险、到期及清理状态 |

`--agent` 是声明的本地标签，省略标签会使用本机操作人员路径。它不具备同一系统用户下的强隔离能力。日志仅覆盖 envup 观察到的动作，不能证明外部项目接受了密码，也不能追踪交付后的每次使用。已有 OpenCode 等服务可能需在新的环境中重启，应用自行保存的副本要另行更新。

## 如果只改密成功了一半

在原资源名上执行 `secret set` 会轮换本机凭据，后续调用立即使用新值。需要保留过渡期时，使用两条明确命名的记录。

1. 新建 `TEST_ACCOUNT_V2`，旧的 `TEST_ACCOUNT` 暂时保留。在 A 授予新记录使用权，用 `envup env bind dev/A ACCOUNT TEST_ACCOUNT_V2` 覆盖共享映射。
2. 让项目 A 完成实际改密并核验登录。用 `envup env show dev/A --json` 查本地覆盖，用 `envup audit --agent alice --action exec --json` 核对交付结果。B 此时仍继承原记录。
3. 在 B 单独授予新权限并切换。如果调用失败，先由 B 确认实际账号状态。确认仍是旧密码后，可以用 `envup env unset dev/B ACCOUNT` 移除局部覆盖并继续继承旧记录。结果不明时先查项目，勿盲目重试改密。
4. 两边登录都通过后，把共享 `dev` 的 `ACCOUNT` 映射切换到新记录，再移除两边的局部覆盖。确认没有其他使用者后撤销旧授权、移除旧记录。需要注销已有会话时在项目完成。

## 多个程序需要使用相同凭据

仅当用户明确接受同会话其他软件也能读取时，预览 `envup secret share API_TOKEN --dry-run`，在集成终端运行 `envup secret share API_TOKEN` 并按提示输入键名。系统库保管原件。共享期间 macOS 命令参数短暂可见，Linux 用户管理器可查询，Windows 在额外确认后写入持久明文注册表。检查 `envup status API_TOKEN` 和新启动的实际消费者。长驻后台进程需要独立重启，重新打开客户端可能复用旧服务。

`envup secret unshare API_TOKEN` 保留凭据并清除会话，已有进程仍可能持有旧值。轮换会更新共享值。清理失败先检查 `envup status API_TOKEN --json`，用 `sync` 重试。共享许可不迁移，已共享的目标凭据要先撤回共享才能替换。

## 离线迁移与恢复

```sh
envup export --output settings.toml
envup secret export credentials.age
```

两个文件只写新路径。普通文件含明文，先检查路径、普通值和备注。独立口令与文件分开保管。目标机器分别预览后再执行对应的导入。

```sh
envup import toml settings.toml --dry-run --json
envup secret import credentials.age --dry-run --json
```

普通冲突默认停止。`--merge --force` 只允许覆盖普通冲突，`--replace` 会移除文件里没有的全局普通键。私密导入的 `--replace` 会清除被替换资源的授权，不覆盖不同的已有目标映射。两个文件分开应用，每步应用前按目标机器当前状态重新预览。只在需要更新全局变量时执行 `sync`。

原生凭据在新机器创建新条目。外部引用需在当地重新确保提供方可用。检查 `secret list --json`、`env show` 与 `grants --json` 后，在本机显式授予所需权限。凭据写入中断先检查配置，再用 `secret cleanup` 对照活跃引用清理。普通会话未完成用 `sync`，启动文件移除中断用 `uninstall`。不得直接搬运 OS 标识、日志或 `state.toml`。

## 验证边界

仓库回归覆盖隔离的 CLI、子进程、伪凭据库、实际口令加密和故障恢复。正式发布另需同一候选版本的三平台真实验证，包含原生库、用户会话、PowerShell、剪贴板和跨平台迁移。`ENVUP_CONFIG_DIR` 仅隔离文件，不能隔离系统会话与原生凭据库。
