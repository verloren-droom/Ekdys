# AI Agent

<img src="assets/logo.svg" alt="Ekdys AI 助手" width="80" height="80">

选择模型、提问或审阅文件修改建议。直接连接模型提供方，无需 Ekdys 账号或自建服务器。

## 选择连接方式

1. 在「插件 → 添加插件」安装 AI 助手，启用并允许「HTTPS 请求」。
2. 打开工作区，点击「选择提供方」。核对请求地址后输入访问密钥，验证通过后选择模型。
3. 点击发送按钮旁的模型名称即可切换、刷新或搜索已加载的模型。右上角可以更换提供方。

客户端在当前工作区的内存中保管密钥，插件脚本无法读取。工作区关闭或撤权时清除密钥。

| 提供方 | 接口 | 身份验证 |
| --- | --- | --- |
| OpenAI · GPT | Responses | Bearer |
| Anthropic · Claude | Messages | `x-api-key` |
| DeepSeek | Chat Completions | Bearer |
| Google · Gemini | generateContent | `x-goog-api-key` |
| 自定义 | OpenAI 兼容的 Chat Completions | Bearer |

自定义网关支持 HTTPS 主机、以 `/v1` 结尾的基础地址或以 `/chat/completions` 结尾的完整端点。网关须在相同前缀下提供 `/models`、公开 IPv4 和受信的 TLS 1.3 证书。

## 提问与回看

- 每次仅发送当前问题和主动选择的文本片段。切换接收方时清除原选段。
- 点击「停止等待」会保留输入。已送达的请求可能计费，结果未知时请核实后再决定是否重发。
- 点击模型旁的圆环查看最近一次请求的输入用量。「最近提问」保留当前工作区内最近 5 条成功问答，关闭工作区后清空。
- 单次问题最多 512 个 UTF-8 字节，请求输出上限为 512 个 token。显示超过 1,024 个 UTF-8 字节的回复时以省略号标记节选。

## 审阅片段修改

1. 点击输入区的加号，选择 1 MiB 以内的 UTF-8 文件。点击首行和末行，最多选取 100 行、8 KiB。
2. 确认接收方和行号后发送。模型会收到问题、起始行和选中原文，文件名留在本机。
3. 在 macOS 上，若建议是完整的单文件 `diff`，点击「审阅修改」，选择本地目标文件，逐段应用或跳过。原文不匹配时先核对文件。

已应用的片段可单独撤回。结束工作区或确认更换审阅会清空撤回记录。新增、删除整文件、重命名及不完整的差异仅作展示。

## 同账号设备

手机和电脑登录同一台 Ekdys Server 后，可从「用户 → 我的设备」发起连接确认。邀请在 120 秒后失效。确认只用于设备识别，远程工作区仍在规划中。[远程开发设计](docs/harness.md#设备发现与远程开发)

## 安装和构建

在仓库根目录运行以下命令。

```sh
npm ci --ignore-scripts
npm --prefix plugins/ai-agent run build
```

`plugins/ai-agent/dist/client/` 可本地安装，`dist/release/` 包含归档和校验清单。实际请求已在 macOS 验证，其他平台的覆盖范围见[平台支持](../../docs/clients/platforms.md)。

[实时预览](../README.md#实时预览) · [多语言](../../sdk/ts/GUIDE.md#多语言) · [开发说明](docs/harness.md) · [图标源文件](assets/logo.svg) · [导出 PNG](../../assets/logos/README.md)
