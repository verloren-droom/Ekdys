# 本机聊天测试

在仓库根目录准备 LAN IPv4/TLS 测试所需的同源构建。省略地址时服务端按受信启动配置选择系统默认出站路由的 RFC 1918 接口地址，证书 SAN 和客户端连接均使用该地址。服务端需要[原生 SQLCipher](../../../../docs/development/m2/storage.md)，在 PATH 中选用 [SDK 指定的 Node 版本](../../../../sdk/ts/README.md)。以下命令使用已准备的本机 SQLCipher 前缀，保留原固定 Rust 工具链。

```sh
npm --prefix sdk/ts run build
node plugins/build.mjs chat-ts
python3 - <<'PY'
from pathlib import Path
import subprocess
from scripts.ekdys_tools.sqlcipher import storage_environment

env, _ = storage_environment(Path(".cache/storage-native/install"))
subprocess.run([env["CARGO"], "build", "--target-dir", "target/product-storage",
                "--locked", "--offline", "--features", "ekdys-server/sqlcipher",
                "-p", "ekdys-server", "-p", "ekdys-worker", "-p", "ekdys-cli"],
               env=env, check=True)
PY
```

## 局域网聊天终端

`PYTHONPATH=. python3 plugins/chat-ts/test/integration/server.py --interactive` 启动实际服务端、worker 和 SQLCipher，并打开双身份测试终端。输入 `quit` 停服并清理临时文件。终端使用合成数据、引导凭据及默认 RFC 1918 HTTPS／WSS 地址；需要指定同一局域网的其他接口时可使用验收入口的 `--local-address`。

私聊可依次输入 `A invite`、`B accept`、`A send 你好`、`B history`、`B read_status`、`B mark_read 1`。已互加好友可用 `A open` 建立首次私聊并返回空窗口，已有活动私聊时该命令直接读取最新窗口。发送后可用 `A retract 1` 撤回本人发出的序号 1。引用回复使用 JSON，例如 `B {"operation":"send","token":"00000000000000000000000000000002","text":"收到","replyTo":1}`。引用示例须在原消息还可读取时提交。好友和群聊使用「账号代号 + JSON」输入。测试终端可为双人操作补上另一方的 `peer`。以下示例适用于新建的测试库，后续操作按实际回执填写邀请编号。

私聊输入 `B search 你好` 查找最近匹配的消息。分页使用 `B {"operation":"search","query":"你好","before":12}`，将 `12` 换成前一页的 `nextBefore`。群聊查询额外提供 `group`，可用 `sender` 指定完整的发送者账号 ID。查询只返回当前会话的可见消息。

输入 `B conversation_window` 可同时查看最新消息、引用预览和当前未读数。定位引用使用 `B {"operation":"conversation_window","around":1}`，往前或往后翻页分别传上次响应中的 `nextBefore` 或 `nextAfter`。查询保持原已读位置，实际读完再执行 `B mark_read 1`。

```text
A {"operation":"friend_request"}
B {"operation":"friend_accept","invitation":1}
B {"operation":"friend_list","after":null}
A {"operation":"group_create","group":"dddddddddddddddddddddddddddddddd","name":"项目讨论"}
A {"operation":"group_invite","group":"dddddddddddddddddddddddddddddddd","peer":"user:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
B {"operation":"group_status","group":"dddddddddddddddddddddddddddddddd"}
B {"operation":"group_accept","group":"dddddddddddddddddddddddddddddddd","invitation":1}
A {"operation":"send","group":"dddddddddddddddddddddddddddddddd","token":"00000000000000000000000000000001","text":"欢迎加入"}
B {"operation":"history","group":"dddddddddddddddddddddddddddddddd","before":null}
```

互加好友后，可以先只列出已接受的好友，再把选中的好友和群名随创建提交。以下使用不同于上例的群 ID，受邀者按实际回执中的编号接受。

```text
A {"operation":"friend_list","after":null,"status":"friend"}
A {"operation":"group_create","group":"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee","name":"读书会","invitees":["user:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"]}
B {"operation":"group_lookup","group":"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"}
B {"operation":"group_accept","group":"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee","invitation":1}
```

`A {"operation":"conversation_list","after":null}` 同时列出会话和已添加的好友，即使从未打开私聊。需要移除时，用 `A {"operation":"friend_remove","friendship":1}`，将编号换成当前回执中的 `friendship`。终端为此双账号用例补齐对端 `peer`。

若群主分享了群 ID，可先由群主开启按 ID 申请，再用两侧终端验证查找、申请与审批。查询返回 `available` 才表示当前可按 ID 申请加入。以下适用于刚创建且尚无邀请的群。其他情况下填写实际返回的编号。

```text
A {"operation":"group_join_settings","group":"dddddddddddddddddddddddddddddddd","enabled":true}
B {"operation":"group_lookup","group":"dddddddddddddddddddddddddddddddd"}
B {"operation":"group_join_request","group":"dddddddddddddddddddddddddddddddd"}
A {"operation":"group_pending","group":"dddddddddddddddddddddddddddddddd","after":0}
A {"operation":"group_join_review","group":"dddddddddddddddddddddddddddddddd","peer":"user:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","invitation":1,"approved":true}
```

会话开通后，可在本机终端保存群条目，并独立读取当前会话摘要。私聊的 `conversation_preview` 会以另一位测试账号为对端；群摘要须明确给出群 ID。

```text
A {"operation":"conversation_save","group":"dddddddddddddddddddddddddddddddd","pinned":true,"muted":false}
A conversation_list
A {"operation":"conversation_preview","group":"dddddddddddddddddddddddddddddddd"}
A {"operation":"conversation_remove","group":"dddddddddddddddddddddddddddddddd"}
```

省略 `--interactive` 自动验证好友申请、群聊邀请与加入审批、群成员权限、双向收发、消息搜索、个人会话列表和重启恢复。增加 `--hold-seconds 840` 会在验证完成后继续提供临时 HTTPS 健康检查，在原授权有效期内自动停服。`--profile-out NEW_FILE.json` 将本次公开服务器配置导出到指定的新文件，省略时由测试进程保管。

这里的 `server-profile.json` 用于验证 HTTPS 健康端点。在同一台机器上打开「设置 → 连接」，从「服务器」行导入文件并核对地址。保存后打开「配置」，点击「验证连接」。[图形登录](../../../../docs/development/local-servers.md#图形登录)使用账号监听器的公开配置。也可按测试输出中的 `origin` 与 `roots_pem` 直接检查健康端点。

```sh
curl --fail --noproxy '*' --cacert ROOTS_PEM https://LAN_IPV4:PORT/health
```

## 半小时手工验收

在客户端打开「设置 → 连接」，从「服务器」行导入本次生成的 `server-login.json`，核对 TLS 证书指纹。所有账号与设备导入同一文件。客户端验证共享地址后打开邮箱密码表单，在服务器所在 Mac 上使用管理员邮箱和密码即可进入服务器管理。普通账号可在获准的测试设备上登录并使用聊天插件。管理员可从「用户 → 服务器管理」查看应用服务的 CPU、内存和插件配置。

macOS 从 [acceptance.py](acceptance.py) 启动临时测试服务，默认使用系统选出的 RFC 1918 私网地址。先按本节准备同源服务端、CLI、worker 和聊天插件包，再用 `sqlcipher` 特性准备 Cargo 的 `ekdys-server` `startup` 测试可执行文件及下方命令所用的原生验收探针。探针复用 macOS 客户端的账号桥。运行目录须为新目录，父目录须已存在。`preflight` 使用单独目录执行聊天操作、依次使用与客户端相同的 CLI 入口离线解析并在线验证公开配置，再验证两个登录角色、受监督聊天服务的加密存储与重启及实际 CPU／内存，最后确认进程回收。`serve` 在受监督应用上创建两个已互加好友的合成账号，使用同源安装包验证私聊、群邀请及群聊，登录预验完成后默认计时 30 分钟并自动回收。已有验收窗口需要延长时，新实例可用 `--stop-at` 指定未来一小时内带时区的截止时间。每个实例有独立的临时账号、连接配置和数据。

```sh
swiftc -O -D EKDYS_CHAT_ACCEPTANCE -o ACCOUNT_PROBE \
  apps/ekdys-client/macos/Runner/AccountSession.swift \
  tests/platform/account/macos_session.swift \
  plugins/chat-ts/test/integration/macos_acceptance.swift

PYTHONPATH=. python3 plugins/chat-ts/test/integration/acceptance.py preflight NEW_PREFLIGHT_DIR \
  --bin-dir target/product-storage/debug --startup-test STARTUP_TEST \
  --account-probe ACCOUNT_PROBE --node NODE_24
PYTHONPATH=. python3 plugins/chat-ts/test/integration/acceptance.py serve NEW_RUN_DIR \
  --bin-dir target/product-storage/debug --startup-test STARTUP_TEST \
  --account-probe ACCOUNT_PROBE --node NODE_24
```

| 材料 | 用途 |
| --- | --- |
| `server-login.json` | 导入一份公开的账号入口及 TLS 信任配置，用于管理员和普通账号登录 |
| `chat-health.json` | 核对聊天监听的 TLS 和 HTTPS 健康状态。实际聊天用下方终端进入两个合成身份 |
| `status.json` | 显示启动结果、带时区偏移的停止时间及可用的异常阶段和错误码 |

私密终端运行 `PYTHONPATH=. python3 plugins/chat-ts/test/integration/acceptance.py credentials RUN_DIR` 显示本次管理员账号和密码。加 `--ordinary` 可显示第一个可登录聊天的普通账号；`--chat-user 1` 和 `--chat-user 2` 显示各自的登录邮箱、密码和可用于加好友的聊天 ID。在 `serve` 时加 `--diagnostics` 才会另起独立的局域网诊断服务。此时运行 `PYTHONPATH=. python3 plugins/chat-ts/test/integration/acceptance.py chat RUN_DIR` 打开实际连接聊天 Server、worker 和 SQLCipher 的双身份终端，操作见[局域网聊天终端](#局域网聊天终端)。终端的单次参考连接最多可用 840 秒，可重新进入继续试用同一临时聊天库。

传入 `--local-address` 可在本机用指定私网 IPv4 测试账号与管理监听。加入 `--chat-source CLIENT_IPV4` 可让另一台指定的局域网设备使用普通账号，管理员入口限同机。管理员登录邮箱由 `--administrator-mailbox` 指定，并作为初始发信邮箱。真正投递时，验收维护者提供独立核对的 `--smtp-endpoint SMTP.json --smtp-roots CA.pem`，管理员在「注册审批 → 发信邮箱」填写发信授权码或令牌。默认 SMTP 端点为合成占位配置。此模式可以测试管理和审批流程；保存发信凭据时会提示验证失败。测试真实发信邮箱需在启动时提供对应服务商的端点和受信根。[邮件部署](../../../../docs/development/local-mail.md)

管理入口监督 SQLCipher 聊天应用。受监督应用的独立当前状态绑定最长 900 秒，测试监督器每 600 秒尝试重新验证控制清单、核对上一代正常停机收据与独立权威、激活应用并恢复原权限选择。休眠、超过请求预算及维护操作也可能影响连接。续期会关闭旧的聊天连接并重新分配聊天端口与账号权威实例。验收工具原子发布新版 `server-login.json`，在 `status.json` 记录 `connectionRevision` 和 `connectionChanged`。已导入旧地址的客户端需重新导入同一路径的文件并连接。工具在验收就绪后开始 30 分钟计时，终态记录实际结束时间及到期、操作者停止或异常原因。密码经私密套接字交付，公开配置只包含连接所需材料。

## 普通账号长连接回归

用例依赖上一步构建的聊天包、CLI 和 worker。直接账号协议及真实 CLI 两条回归在回环 TLS 中使用两个合成普通账号依次登录，验证好友、私聊、群聊及旧会话拒绝。直接协议回归同时核对跨包调用拒绝。部署参数见[独立应用进程的账号插件监听](../../../../docs/development/local-servers.md#独立应用进程的账号插件监听)，原生桥接可用公开登录配置运行这份已安装的聊天包。[账号会话契约](../../../../docs/contracts/host/accounts.md#同一账号连接中的插件会话)

```sh
python3 - <<'PY'
from pathlib import Path
import subprocess
from scripts.ekdys_tools.sqlcipher import storage_environment

env, _ = storage_environment(Path(".cache/storage-native/install"))
env["EKDYS_TEST_CLI"] = str(Path("target/product-storage/debug/ekdys-cli").resolve(strict=True))
subprocess.run([env["CARGO"], "test", "--target-dir", "target/product-storage",
                "--locked", "--offline", "-p", "ekdys-server", "--features", "sqlcipher",
                "--lib", "accounts::users::tests::plugin_application",
                "--", "--ignored"], env=env, check=True)
PY
```

客户端和服务端的包目录及安装摘要见[构建和试用聊天](../../README.md#从源码构建)。

同一系统用户同时只能启动一份交互验收，重复启动会报告 `acceptance_already_running`。默认运行管理监督器及其业务子进程。独立预检会自行创建并回收诊断服务。
