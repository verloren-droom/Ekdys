# 聊天开放接口

聊天服务端插件公开版本 1 的只读查询。管理员在同一 Unix SQLCipher Server 实例中显式装配聊天提供方和一个消费者。受信账号调用方选择会话和操作，聊天负责判定账号当前能读取的字段。宿主负责包准入、能力、期限和在途复核。 [同宿主只读插件 API](../../../docs/contracts/host/plugin-host.md#同宿主只读插件-api)

## 可调用操作

提供方 ID 为 `dev.ekdys.chat-ts`。群 ID 和对端账号 ID 均为完整的 32 位小写十六进制。会话键沿用聊天列表的 `group:<群 ID>` 或 `peer:<对端账号 ID>`。调用账号来自原认证会话。每次读取一条聊天记录，拒绝额外输入字段。

| 操作范围 | 输入 | 结果 |
| --- | --- | --- |
| `api:dev.ekdys.chat-ts/conversation/1/group-overview` | `{group}` | `{name, role, count}`，由同一份记录返回群名、本人角色和未读数。群名最多 80 UTF-8 字节，角色为 `owner`、`admin` 或 `member` |
| `api:dev.ekdys.chat-ts/conversation/1/unread-by-key` | `{key}`，填入会话键 | `{count}`，当前账号在所选群聊或私聊的未读数 |

所有字段都是文本。`count` 为 `"0"` 至 `"32"` 的规范十进制文本，从本人当前的已读位置统计对方发出的未撤回消息。群成员的已读位置受加入位置约束。查询不会推进已读或修改会话。群查询只接受当前成员。未加入、已退出、已解散及未知群统一拒绝。私聊只接受当前账号参与且已建立的会话，对端为本人、关系尚未建立或已结束时均拒绝。正文、成员列表、附件、发送和枚举均超出本接口范围。

## 调用方式

1. **声明消费者。**在服务端消费者清单声明提供方依赖和 `host.app.invoke`，作用域取表中的完整操作名。每个消费者绑定一个精确范围。只展示未读数时用 `unread-by-key`，需要群名和本人角色时用 `group-overview`。管理员按签名部署选定双方包并批准相关权限。
2. **选定调用。**受信调用方从用户选定的会话和本次操作构造请求。调用结果继续遵守账号与插件实例绑定。使用 `server connect-account` 的受信账号通道。CLI 图形组件的 `accountRequest` 入口目前不承载跨插件调用。
3. **处理响应。**消费者按 SDK 的两段式处理，先请求选定查询，再校验投影并返回展示所需结果。未授权、无权限、超限或实例失效都走拒绝路径。传输中断由上层明确提示，按用户动作重新查询。 [SDK 示例](../../../sdk/ts/GUIDE.md#调用其他插件的只读-api)

从开发期的 `summary` 迁移时，改用 `group-overview` 并读取 `name`。从群未读 `unread` 迁移时，改用 `unread-by-key` 并把群 ID 放入 `{key: "group:<群 ID>"}`。清单、请求和结果校验须一起更新。旧操作直接拒绝。

## 最小接入示例

使用 [未读查询消费者清单](../examples/unread-by-key/plugin.json) 和 [处理器](../examples/unread-by-key/plugin.js) 作为起点。受信账号调用方用 SDK 编码本次选择，再将结果作为 `plugincall.value` 发送。

```ts
import { createPluginApiRequest } from "@ekdys/plugin-sdk";

const value = createPluginApiRequest({
  consumer: "dev.ekdys.test.chat-unread-by-key",
  scope: "api:dev.ekdys.chat-ts/conversation/1/unread-by-key",
  input: { key: selectedConversationKey },
});
```

`selectedConversationKey` 取用户当前所选会话的 `key`。成功时状态为 `plugin-read`，`value` 是形如 `{"count":"3"}` 的 JSON 文本。显示未读数时把 `count` 转为数值。`plugin-rejected` 表示本次查询未交付数据，界面可显示不可用。需要群概览时可参照对应的 [消费者清单](../examples/group-overview/plugin.json) 和 [处理器](../examples/group-overview/plugin.js)。 [账号通道与回执](../../../docs/contracts/host/accounts.md#同一账号连接中的插件会话)
