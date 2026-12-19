# DeepSeek Harness (DSH) Typert Wire Protocol Specification

> 本文档从 DSH 上游实现（`packages/client/connection`、`packages/client/file-upload`、`packages/api/gateway`、`packages/api/remotes` 及各核心 Controller）精确提取，作为 `dsh-client-rs`（Native / WASM）与后续 Dioxus 多端客户端的唯一线协议契约。

---

## 1. 传输拓扑与端点总览

| 通道 | 路径 | 传输方式 | 认证 | 用途 |
| :--- | :--- | :--- | :--- | :--- |
| 健康探针 | `GET` / `HEAD /healthz` | HTTP | 匿名（仍受 Host 信任栅栏约束） | `api-server-runtime` 就绪检查（`503` -> `200`，含 `web: true/false`） |
| 浏览器 Cookie 会话 | `GET /auth/status`、`POST /auth/session`、`POST /auth/logout` | HTTP JSON | `static-token-auth` | 同源 `HttpOnly; SameSite=Strict; Secure` HMAC Cookie 登录与注销 |
| 一元 RPC | `POST /api/<namespace>/<method>` | HTTP JSON（响应可为 JSON 或 Multipart） | 必需 | 所有非流式 Typert Remote 方法及 `$events/result` |
| 原始二进制上传 | `POST /api/session/uploadFileBinary` | HTTP Streaming `application/octet-stream` | 必需（仅 Owner） | 上传会话附件/图片，返回 `receiptId` |
| 会话导出与改动 Diff | `GET /api/session.markdown`、`GET /api/session.export`、`GET /api/changes.summary`、`GET /api/changes.diff` | HTTP GET（Markdown / ZIP / JSON） | 必需（Owner） | 导出对话记录与读取 `workspace-changes` 文件改动摘要/Hunk Diff |
| 多路复用流 | `GET /api/remote.mux` | WebSocket Upgrade（纯 Text JSON 帧） | 必需 | 所有 `@Remote({ mode: 'stream' })` 及 `$events` 实时流 |

端点路径校验规则（`packages/client/connection/src/rpc-host.ts`）：
- 每个路径段必须匹配 `/^[A-Za-z0-9_$.-]+$/`，禁止空段、`.`、`..`。
- 普通 Remote 方法严格为两段 `<namespace>/<method>`；网关内部流为 `$events`，内部回传为 `$events/result`。

---

## 2. 信任栅栏与认证协议

每次 HTTP 请求与 WebSocket Upgrade 请求在进入业务路由前，按固定顺序经过两层校验（`packages/client/connection/src/api-request-trust.ts`、`rpc-host.ts`）：

### 2.1 Host / Origin 信任栅栏（失败返回 `403`）

1. **必须存在 `Host` 头**，且经 WHATWG URL 解析后的主机必须满足以下三者之一：
   - Loopback 主机（`localhost`、`127.0.0.1`、`[::1]` 等）；
   - WebServer 监听的 `bindHost` 字面量；
   - `trustedHosts`（`DSH_TRUSTED_HOSTS`）白名单项（`host:port` 精确匹配端口，无端口 `host` 匹配任意端口）。
2. **`Sec-Fetch-Site: cross-site`** 一律拒绝（`403`）。
3. 若存在 **`Origin` 头**，其 scheme 必须为 `http:` 或 `https:`，且规范化后的 `origin.host` 必须与 `Host` 完全一致（不允许 `"null"`）。原生客户端（Rust / CLI / Mobile）不发送 `Origin` 时直接通过本项。

### 2.2 Bearer Token 与设备绑定 Cookie 认证（失败返回 `401` / `503`）

在纯 API Server（`static-token-auth` 插件）下：
- **原生客户端（Desktop / iOS / Android / `dsh-tui`）**：在 HTTP `/api/*` 与 WS `/api/remote.mux` 握手头携带 `Authorization: Bearer <token>`（支持 `.env` 主密钥 `DSH_API_TOKEN` 或 `auth-tokens.json` 中任一未吊销的设备 Token）。
- **同源浏览器 / PWA（WASM）**：先通过 `POST /auth/session`（带 `Authorization: Bearer <token>`）换取同源 `HttpOnly; SameSite=Strict; Secure` Cookie `dsh_session=<tokenId>.<hmac>`（向后兼容旧版 v1 Cookie）；后续同源 `fetch("/api/*")` 与 `WebSocket("wss://dsh.example.com/api/remote.mux")` 由浏览器自动附带 Cookie。`GET /auth/status` 返回 `{ authenticated, tokenId?, label? }`；`POST /auth/logout` 立即清除 Cookie。
- **常量时间校验与单设备即时吊销**：服务端使用 SHA-256 + `crypto.timingSafeEqual` 扫描所有活跃令牌并热重载 `auth-tokens.json`；吊销某个设备 `tokenId` 后，其 Bearer Token 与设备绑定 Cookie 均立即失效（`401`），不影响其他设备；认证通过后统一签发共享常驻 `owner` `PeerScope`（`principal: { kind: 'owner' }`，`interactions: 'answer'`），确保 `$events/result` 满足 `client.peer === peer`。

---

## 3. 一元 RPC（HTTP `POST /api/<endpoint>`）

### 3.1 请求封包（`ClientRequest`）

- Method：`POST`
- Header：`Content-Type: application/json`（大小写不敏感，可带 `; charset=utf-8`）
- Body 上限：默认 `300 MiB`（`DEFAULT_MAX_REQUEST_BODY_BYTES`），超出返回 HTTP `413`。
- Body JSON：
  ```json
  {
    "type": "client-request",
    "rpcId": "<client-generated-uuid>",
    "method": "<namespace>/<method>",
    "payload": {
      "args": {
        "<wireParamName>": "<jsonValue>"
      }
    }
  }
  ```
- `method` 字段必须与 URL 路径中的 `<endpoint>` 完全一致，否则返回 `gateway/bad-request`。
- `payload` 必须是一个仅包含 `"args"` 键的普通对象，且 `payload.args` 必须是普通 JSON 对象。

### 3.2 参数精确校验与 Lookup 映射（`assertExactArguments`）

Typert 网关对 `payload.args` 做**严格键集合校验**（多键或缺失必填键均返回 `gateway/arguments-invalid`）：
- `signal: AbortSignal` 不出现在 `args` 中（绑定到 HTTP/WS 取消生命周期）。
- 可选 JSON 参数可省略键；**但不能传 `undefined` 或非法非有限数字**。
- 特殊服务端对象的 Wire 字段名映射（全仓库仅以下 3 个）：

| TypeScript 参数 / Context | Wire 字段名（`args` 中的键） | Wire 值类型 |
| :--- | :--- | :--- |
| `agent: Agent` 或 `@Remote({ context: 'agent' })` | `agentId` | `SessionId` (`string`) |
| `session: Session` | `sessionId` | `SessionId` (`string`) |
| `workspaceFileScope: WorkspaceFileScope` | `workspaceFileScopeId` | `SessionId` (`string`) |

### 3.3 响应封包（`ServerResponse`）

#### HTTP 传输层错误（非 `200`）
- `403`：Host / Origin 信任栅栏拒绝，或非 Owner 访问 Exact Fetch Route。
- `401`：认证缺失或 Token 无效。
- `404`：方法不是 `POST`、路径非法或端点未注册。
- `413`：请求体超过 `300 MiB`。
- `415`：`Content-Type` 不是 `application/json`。
- `400`：请求体不是合法 JSON。
- `500`：处理器抛出了未捕获的宿主内部异常。

#### JSON 响应（`200 OK`, `Content-Type: application/json`）

成功（当业务方法返回 `void` / `undefined` 时，`"value"` 键可能被省略）：
```json
{
  "type": "server-response",
  "rpcId": "<echoed-rpcId>",
  "result": {
    "ok": true,
    "value": {}
  }
}
```

业务/网关错误（依然返回 HTTP `200`）：
```json
{
  "type": "server-response",
  "rpcId": "<echoed-rpcId>",
  "result": {
    "ok": false,
    "error": {
      "code": "gateway/arguments-invalid",
      "message": "typert gateway: ...",
      "details": { "endpoint": "session/list" }
    }
  }
}
```
客户端必须验证响应 `rpcId` 与请求 `rpcId` 一致。

#### 二进制附件 Multipart 响应（`200 OK`, `Content-Type: multipart/form-data; boundary=...`）

当业务结果包含 `Uint8Array` 字段（例如 `workspaceFiles/readBytes`）时，Host 自动切换为 `multipart/form-data`（`packages/client/connection/src/rpc-host.ts`、`client/rpc.ts`）：
1. Part `"metadata"`（文本）：JSON 化的 `ServerResponse` 加上 `attachments` 数组，其中原二进制位置在 `result.value` 中以 `null` 占位：
   ```json
   {
     "type": "server-response",
     "rpcId": "<echoed-rpcId>",
     "result": {
       "ok": true,
       "value": { "absolutePath": "/...", "version": "...", "offset": 0, "data": null, "eof": true }
     },
     "attachments": [
       { "path": ["data"], "codec": "bytes", "part": "bytes-0" }
     ]
   }
   ```
2. Part `"bytes-0"`, `"bytes-1"`, ...（二进制）：每个附件的原始字节流。
3. 客户端按 `attachment.path`（对象键或数组下标序列）定位到 `null` 占位符，替换为对应二进制字节。字段不能重复，也不能有未引用的多余 Part。

### 3.4 网关基础错误码（`packages/api/gateway/src/remote-error-codes.ts`）

- 常见网关码：`gateway/bad-request`、`gateway/arguments-invalid`、`gateway/input-invalid`、`gateway/invocation-unavailable`、`gateway/service-unavailable`、`gateway/method-unavailable`、`gateway/definition-unavailable`、`gateway/signature-invalid`、`gateway/context-not-found`、`gateway/context-unavailable`、`gateway/context-failed`、`gateway/lookup-not-found`、`gateway/lookup-unavailable`、`gateway/lookup-failed`、`gateway/interactions-forbidden`、`gateway/peer-disposed`、`gateway/protocol`、`gateway/uplink-overflow`、`gateway/cancelled`、`gateway/internal`。
- 权限拒绝码：`remote-access/denied`。
- 客户端本地重试哨兵码（仅客户端内部产生，不经网络）：`gateway/carrier-lost`。

---

## 4. 原始二进制流式上传（`POST /api/session/uploadFileBinary`）

精确 Fetch 路由（`packages/client/file-upload/src/http-route.ts`），仅允许 `owner` Peer：
- Method：`POST`（其他返回 `405`）
- Header：`Content-Type: application/octet-stream`（其他返回 `415`）
- Query 参数：
  - `sessionId`（必填，缺失返回 `400`）
  - `name`（可选，原始文件名，服务端会做净化）
  - `mediaType`（可选，例如 `image/png`；传入时按 Prompt 图片规范化入库，省略时作为普通文件原样入库）
- Body：原始文件字节流（流式消费，不受 300 MiB 缓冲上限限制）。
- Response：HTTP `200`, `Content-Type: application/json; charset=utf-8`（**注意：不包 `server-response` 外壳**）：
  ```json
  { "ok": true, "value": { "receiptId": "...", "file": { ... } } }
  ```
  或图片上传：
  ```json
  { "ok": true, "value": { "receiptId": "...", "image": { ... } } }
  ```
  或失败：
  ```json
  { "ok": false, "error": { "code": "...", "message": "...", "details": {} } }
  ```
- 后续在 `session/prompt` 中通过 `{ "type": "file", "receiptId": "..." }` 引用该附件。

---

## 5. WebSocket 多路复用流协议（`GET /api/remote.mux`）

所有实时流共享一条 WebSocket 连接（`packages/api/gateway/src/stream-protocol.ts`、`stream-server.ts`）。

### 5.1 物理层约束
- **仅接受 Text Frame（UTF-8 JSON）**：客户端发送 Binary Frame 将立即触发 `1003 text messages required` 断连；发送非法 JSON、非法帧结构或重复活跃 `streamId` 的 `open` 触发 `1008 invalid Remote stream request` 断连。
- **服务端心跳**：默认每 `2000 ms` 发送一次 WebSocket Ping 控制帧；连续 `2` 次未收到 Pong（或任何消息/异步写完成活动）则服务端 `terminate()` 连接。Rust `tokio-tungstenite` 需自动响应 Ping -> Pong。
- **压缩**：默认开启 `permessage-deflate`（`level: 1`，仅对长度 `>= 1024` 字符的下行帧压缩），客户端可按需协商或关闭扩展。
- **流控与背压**：
  - 上行单流缓冲上限：`streamInboxBytes = 262144`（256 KiB），超限返回 `error` 帧（`code: "gateway/uplink-overflow"`）。
  - 下行单连接缓冲上限：`streamOutboxBytes = 1048576`（1 MiB），超限时暂停拉取该连接上各流数据源。
- **宽容语义**：对已结束/不存在的 `streamId` 发送 `item` / `end` / `cancel` 会被服务端静默忽略（避免并发竞态断连）。

### 5.2 精确 7 帧协议（严格键集 `exactKeys`）

#### 客户端 -> 服务端（4 种帧）

1. **`open`** — 打开一条逻辑流：
   ```json
   {
     "type": "open",
     "streamId": "<non-empty-unique-id>",
     "endpoint": "<namespace>/<method> | $events",
     "payload": { "args": {} }
   }
   ```
2. **`item`** — 向双向流（如 `terminal/attach`）推送一条上行数据（`value` 键可省略表示 `undefined`）：
   ```json
   { "type": "item", "streamId": "<id>", "value": {} }
   ```
3. **`end`** — 上行半关闭（客户端不再发送 `item`；之后再发 `item` 将触发 `gateway/protocol`）：
   ```json
   { "type": "end", "streamId": "<id>" }
   ```
4. **`cancel`** — 取消逻辑流（幂等，释放服务端迭代器和信号）：
   ```json
   { "type": "cancel", "streamId": "<id>" }
   ```

#### 服务端 -> 客户端（3 种帧）

5. **`item`** — 推送一条下行数据（`value` 键可省略）：
   ```json
   { "type": "item", "streamId": "<id>", "value": {} }
   ```
6. **`error`** — 逻辑流终结错误（终态，不再有后续帧）：
   ```json
   {
     "type": "error",
     "streamId": "<id>",
     "error": { "code": "...", "message": "...", "details": {} }
   }
   ```
7. **`end`** — 逻辑流正常结束（终态，不再有后续帧）：
   ```json
   { "type": "end", "streamId": "<id>" }
   ```

### 5.3 断线重连约定
- 当物理 WebSocket 关闭时，所有在途逻辑流均视为发生可重试载体中断（`gateway/carrier-lost`）。
- 客户端使用指数退避（建议 `500ms -> 1s -> 2s -> 4s -> 8s -> 15s` + 随机抖动）重连 `/api/remote.mux`，重建成功后重新 `open` `$events`、`workspace/follow`、`session/control` 及当前活跃会话的 `session/follow`；因为所有 follow/control 流的首帧都是完整 `baseline` / `snapshot`，状态天然幂等恢复。

---

## 6. 转发事件流（`$events`）与交互回传（`$events/result`）

### 6.1 打开 `$events` 流

客户端通过 `/api/remote.mux` 发送：
```json
{ "type": "open", "streamId": "ev-1", "endpoint": "$events", "payload": { "args": {} } }
```
服务端首先推送一条 `ready` 帧，随后持续推送 `emit`、`waterfall`、`cancel` 帧：

1. **`ready`**（首帧，绑定本代连接的 `clientId`）：
   ```json
   {
     "type": "ready",
     "clientId": "<uuid>",
     "host": { "home": "/root" }
   }
   ```
   重连打开新的 `$events` 时，Host 会立即将当前所有未结算的 `waterfall`（审批/提问）重投给该 `owner` 流。

2. **`emit`**（单向广播通知）：
   ```json
   {
     "type": "emit",
     "event": "api-session/status",
     "args": ["<sessionId>", true]
   }
   ```

3. **`waterfall`**（需客户端应答的交互请求，如工具审批、用户提问）：
   ```json
   {
     "type": "waterfall",
     "event": "approval/request",
     "eventId": "<uuid>",
     "agentId": "<sessionId>",
     "request": {
       "toolName": "shell_exec",
       "callId": "call_123",
       "reason": "..."
     }
   }
   ```
   注意：服务端投递前已剥离 `agent` 与 `signal` 字段（`projectRemoteEventRequest`），`agentId` 提升为帧顶层字段。

4. **`cancel`**（Host 取消或已被其他端结算，客户端应立即关闭对应弹窗）：
   ```json
   {
     "type": "cancel",
     "eventId": "<uuid>"
   }
   ```

### 6.2 白名单转发事件（`packages/api/remotes/src/remote-events.ts`）

- **Waterfall（需回传 `$events/result`）**：
  - `approval/request`：
    - `request`: `{ toolName: string, callId?: string, reason?: string, displayReason?: Record<string, string> }`
    - 应答 `outcome.value`（`ApprovalOutcome`）：`"allowed-once" | "rejected" | "cancelled" | "unavailable"`
  - `user-questions/request`：
    - `request`: `{ questions: AskUserQuestionItem[], wait?: { callId: string, timed?: boolean } }`
    - `AskUserQuestionItem`: `{ id, question, detail?, header?, options?: [{ label, description? }], multiSelect?, intent?: { kind: 'plan-review' | 'approval', ... } }`
    - 应答 `outcome.value`（`AskUserQuestionAnswer`）：`{ answers: [{ id: string, selected: string[], custom?: string }] }`
- **Emit（高频核心通知）**：
  - `api-session/added` -> `[SessionSummary]`
  - `api-session/removed` -> `[sessionId]`
  - `api-session/status` -> `[sessionId, running: boolean]`
  - `api-session/activity` -> `[sessionId, updatedAt: number]`
  - `api-session/error` -> `[sessionId, message: string]`
  - `agent-preset/selected` -> `[sessionId, agentPreset]`
  - `plugin-manager/changed`、`plugin-manager/install-log`、`plugin-manager/install-state`、`plugin-manager/update-state`、`plugin-market/changed`
  - `settings/document-updated`、`llm/adapters-updated`、`llm/models-updated`、`credentials/record-updated`、`credentials/reference-updated`
  - `commands/change`、`goal/activation-changed`、`schedule/changed`、`permission-presets/catalog-changed`、`web/providers-changed`、`deepseek-account/*`、`cordis/*`

### 6.3 回传交互结果（HTTP `POST /api/$events/result`）

使用标准 `client-request` 信封调用 `method: "$events/result"`，`payload.args` 必须严格包含 `clientId`、`eventId`、`outcome` 三键：
```json
{
  "type": "client-request",
  "rpcId": "<uuid>",
  "method": "$events/result",
  "payload": {
    "args": {
      "clientId": "<ready.clientId>",
      "eventId": "<waterfall.eventId>",
      "outcome": { "kind": "result", "value": "allowed-once" }
    }
  }
}
```
`outcome` 三种合法分支（严格键检查）：
- `{ "kind": "result", "value": <json> }`（`value` 可省略）：认领并结算该 waterfall。
- `{ "kind": "next" }`：本客户端不处理，委派给下一个监听者。
- `{ "kind": "rejected", "error": { "name": "Error", "message": "...", "code"?: "...", "details"?: <json> } }`：以异常拒绝该 waterfall。

---

## 7. 核心 Controller 端点与 Schema 目录

> 下表所有 `args` 键名均已与 `@Remote` 方法签名及 `typert.lookups` 逐一核对。

### 7.1 `session` 命名空间（`packages/api/session-controller`）

| Endpoint | 模式 | `payload.args` 精确键 | 返回值 / 流帧类型 |
| :--- | :--- | :--- | :--- |
| `session/list` | unary | `{ "_request": { "cursor"?: string } }`（**注意下划线 `_request`**） | `{ items: SessionSummary[] }` |
| `session/search` | unary | `{ "request": { "query": string } }` | `{ items: [{ sessionId, snippet }], hasMore: boolean }` |
| `session/create` | unary | `{ "request": { "workspaceId"?: string, "cwd"?: string, "sessionId"?: string, "agentPreset"?: string } }` | `{ sessionId: string, agentPreset?: string }` |
| `session/selectModel` | unary | `{ "request": { "sessionId", "provider", "model", "reasoningEffort"? } }` | `{ selected: ModelSelection }` |
| `session/rename` | unary | `{ "request": { "sessionId", "title" } }` | `{ title: string, seq: number }` |
| `session/fork` | unary | `{ "request": { "sessionId", "atSeq"?, "allowMigration"?, "origin"?: "side" } }` | `{ sessionId: string }` |
| `session/prompt` | unary | `{ "request": { "requestId", "sessionId", "mode": "queue" \| "steer", "content": PromptContentPart[], "clientTimeZone"? } }` | `{ accepted: true }` |
| `session/updateQueue` | unary | `{ "request": { "sessionId", "itemId", "action": QueueAction } }` | `{ accepted: true }` |
| `session/cancel` | unary | `{ "request": { "sessionId" } }` | `{ accepted: true }` |
| `session/events`（别名 `page`） | unary | `{ "request": { "address": SessionAddress, "throughSeq"?, "beforeSeq"?, "maxMessages"?, "turnWindow"? } }` | `{ records: SessionEventEntry[], hasMore: boolean, cursor: number }` |
| `session/state` | unary | `{ "request": { "sessionId" } }` | `SessionState` (`cursor, active, running, queue, pendingInput`) |
| `session/wait` | unary | `{ "request": { "sessionId", "timeoutMs"?, "afterSeq"?, "maxMessages"? } }` | `{ reason: "idle" \| "input-required" \| "timeout", state, output: { records, truncated } }` |
| `session/projections` | unary | `{ "request": { "sessionId" } }` | `{ kind: "sequenced", asOfSeq, values } \| { kind: "migration-required", values } \| null` |
| `session/attachment` | unary | `{ "request": { "sessionId", "attachment": ImageAttachmentRef } }` | `{ attachment, data: base64 }` |
| `session/follow` | stream | `{ "request": { "address": SessionAddress, "maxMessages"?, "turnWindow"?, "activate"?: boolean, "assistantStream"?: true } }` | `SessionFollowFrame`：`snapshot` -> `event` / `assistant-stream` |
| `session/control` | stream | `{}` | `SessionControlFrame`：`baseline` -> `projection` |
| `session/observeEvent` | stream | `{ "request": { "address": SessionAddress } }` | `{ type: "ready" } \| { type: "event", event }` |
| `session/observeState` | stream | `{ "request": { "sessionId" } }` | `SessionState` |
| `session/observeProjections` | stream | `{ "request": { "sessionId" } }` | `{ type: "ready" } \| { type: "projection", seq, changes }` |

关键结构速查：
- `SessionAddress`：`{ kind: "session", sessionId }` 或 `{ kind: "subagent", parentSessionId, childSessionId, mode }`.
- `PromptContentPart`：`{ type: "text", text }` | `{ type: "image", mediaType, data, name? }` | `{ type: "file", receiptId }`.
- `SessionWireEvent`：`{ type, seq, time, data, ignorable?, sourceEventSeqs?, surfaceOp? }`。核心事件 `type`：
  - `turn/start` (`{ turn }`), `turn/end` (`{ turn, reason }`), `step/start`, `step/end`
  - `user/message` (`{ id, role: "user", content: ContentBlock[], source }`)
  - `assistant/message` (`{ turn, step, message: { id, role: "assistant", content: ContentBlock[], source }, stream, usage?, interrupted? }`)
  - `assistant/attempt` (`{ turn, step, stream }`)
  - `tool/call` (`{ turn, step, callId, name, arguments }`)
  - `tool/result` (`{ turn, step, message: { id, role: "tool", toolCallId, isError?, content: ContentBlock[], source }, error?, meta? }`)
  - `approval/asked` / `approval/decided`
  - `permission/preset`、`agent/inbox/spliced`、`command/run` / `command/done`
  - `workspace/changes`（同 turn 后到覆写先到）、`deliverables/presented`
  - `plan/mode`、`goal/change`、`feedback/message-put` / `feedback/message-delete`
  - `subagent/catalog`、`team/mode`、`team/task`
  - `tool-workflow/run-start`、`tool-workflow/agent-start`、`tool-workflow/agent-end`、`tool-workflow/run-end`
  - `workspace-root/change`、`plugin:worktree/created`、`plugin:worktree/entered`、`plugin:client-ui-sidechat/forked`
- 常用 Session 投影键（`SessionProjectionBaseline.values`）：`title`、`model`、`workingDirectory`、`worktree`、`sideConversations`、`permissions`、`inbox`、`plan`（注意不是 `planMode`）、`goal`、`sessionStats`（整会话回合/步骤/耗时/TTFT/解码吞吐统计）、`turnOutline`（按回合提取的 `{ turn, seq, prompt, response }` 导航大纲）、`subagentCatalog`、`subagentTiming`、`subagent`、`agentTeam`。
- `ContentBlock`：`text` (`{ type: "text", text }`), `reasoning` (`{ type: "reasoning", text }`), `tool-call` (`{ type: "tool-call", id, name, arguments }`), `image`, `file`, `tool-addition`, `tool-removal`（开放扩展，未知 `type` 优雅降级）。
- `SessionAssistantStreamFrame`（`session/follow` 在 `assistantStream: true` 时下发）：
  - `start`：`{ type: "start", attemptId, revision, startedAfterSeq, turn, step }`
  - `chunk`：`{ type: "chunk", attemptId, revision, index, time, chunk: StreamChunk }`
    - `StreamChunk`：`block-start` | `text-delta` (`{ index, text }`) | `reasoning-delta` (`{ index, text }`) | `tool-call-delta` (`{ index, id, name?, argumentsDelta }`) | `block-end` | `usage` | `finish`
  - `end`：`{ type: "end", attemptId, revision, index, outcome: { kind: "committed", eventType, seq } | { kind: "abandoned" } }`

### 7.2 `skills` 命名空间（`packages/api/session-controller/src/skill-catalog.ts`）

| Endpoint | 模式 | `payload.args` | 返回值 |
| :--- | :--- | :--- | :--- |
| `skills/list` | unary | `{ "request": { "sessionId": string } }` | `{ skills: [{ path?, name, description, whenToUse?, modelInvocable }] }` |

### 7.3 `workspace` 与 `directoryPicker` 命名空间（`packages/api/workspace-controller`）

| Endpoint | 模式 | `payload.args` | 返回值 / 流帧 |
| :--- | :--- | :--- | :--- |
| `workspace/follow` | stream | `{}` | `{ type: "baseline", value: WorkspaceBaseline }` 后接 `replace \| upsert \| remove \| order \| archived \| pinned` |
| `workspace/create` | unary | `{ "request": { "path": string } }` | `{ workspace: WorkspaceView, created: boolean }` |
| `workspace/initializeDefault` | unary | `{}` | `{ workspace: WorkspaceView } \| undefined` |
| `workspace/rename` | unary | `{ "request": { "workspaceId", "title" } }` | `{ workspace: WorkspaceView }` |
| `workspace/delete` | unary | `{ "request": { "workspaceId" } }` | `{ deleted: true }` |
| `workspace/insertBefore` | unary | `{ "request": { "workspaceId", "beforeWorkspaceId"? } }` | `{ workspaceIds: string[] }` |
| `workspace/insertSessionBefore` | unary | `{ "request": { "workspaceId", "sessionId", "beforeSessionId"? } }` | `{ workspace: WorkspaceView }` |
| `workspace/archiveSession` | unary | `{ "request": { "sessionId", "stopActivity"?: boolean } }` | `{ archivedSessionIds: string[] }` |
| `workspace/unarchiveSession` | unary | `{ "request": { "sessionId" } }` | `{ archivedSessionIds: string[] }` |
| `workspace/archiveAllSessions` | unary | `{ "request": { "workspaceId" } }` | `{ archivedSessionIds, newlyArchivedSessionIds }` |
| `workspace/pinSession` | unary | `{ "request": { "sessionId" } }` | `{ pinnedSessionIds: string[] }` |
| `workspace/unpinSession` | unary | `{ "request": { "sessionId" } }` | `{ pinnedSessionIds: string[] }` |
| `directoryPicker/list` | unary | `{ "path"?: string }` | `{ path, home, crumbs: DirectoryEntry[], entries: DirectoryEntry[], truncated }` |
| `directoryPicker/createDirectory` | unary | `{ "path": string, "name": string }` | `string`（新建绝对路径） |

### 7.4 `workspaceFiles` 命名空间（`packages/api/workspace-files`）

> 所有方法均使用 `workspaceFileScopeId` 作为 Session 作用域 Wire 字段名（值为 `sessionId`）。

| Endpoint | 模式 | `payload.args` | 返回值 / 流帧 |
| :--- | :--- | :--- | :--- |
| `workspaceFiles/list` | unary | `{ "workspaceFileScopeId": SessionId, "path": string }`（根目录传 `"."`，响应 `path` 为 `""`） | `{ path, entries: [{ name, type: "file"\|"directory"\|"other", size? }], truncated }` |
| `workspaceFiles/stat` | unary | `{ "workspaceFileScopeId": SessionId, "path": string }` | `{ absolutePath, version, bytes? }` |
| `workspaceFiles/read` | unary | `{ "workspaceFileScopeId": SessionId, "path": string, "range": { "offset"?: number (>=1, 1-based), "limit"?: number } }` | `{ absolutePath, version, bytes?, offset, text, lines, eof }` |
| `workspaceFiles/readBytes` | unary | `{ "workspaceFileScopeId": SessionId, "path": string, "options": { "range"?: { "offset"?, "length"? }, "baseFile"? } }` | **Multipart** 响应，拼回 `{ absolutePath, version, bytes?, offset, data: Uint8Array, eof }` |
| `workspaceFiles/search` | unary | `{ "workspaceFileScopeId": SessionId, "request": { "query", "excludedPaths": string[], "includeHidden": boolean, "respectGitignore": boolean } }` | `{ matches: [{ path, type }], truncated, incomplete }` |
| `workspaceFiles/changes` | stream | `{ "workspaceFileScopeId": SessionId, "path": string }` | `{ kind: "ready" } \| { kind: "change", change: { absolutePath, version } \| { absolutePath, absent: true } }` |

### 7.5 `settings`、`models`、`credentials` 与 `agentPresets`

| Endpoint | 模式 | `payload.args` | 返回值 |
| :--- | :--- | :--- | :--- |
| `settings/describe` | unary | `{}` | `{ writable, hasDocument, namespaces: SettingsNamespaceView[] }` |
| `settings/update` | unary | `{ "ns": string, "patch": object, "expectedRevision"?: number }` | 更新后的命名空间视图 |
| `settings/replace` | unary | `{ "ns": string, "section": object, "expectedRevision"?: number }` | 替换后的命名空间视图 |
| `settings/mutate` | unary | `{ "ns": string, "ops": SettingsPathOpView[], "expectedRevision"?: number }` | 变更后的命名空间视图 |
| `models/catalog` | unary | `{}` | `{ default: ModelCatalogSelection, routableProviders: string[], groups: ModelProviderGroup[], failures: ModelCatalogFailure[] }` |
| `llm/listProviders` | unary | `{}` | `LlmProviderInfo[]` |
| `llm/listConfigurableProviders` | unary | `{}` | `ConfigurableProviderInfo[]` |
| `llm/discoverModels` | unary | `{ "provider": string }` | `{ models: DiscoveredModelInfo[] }` |
| `credentials/describe` | unary | `{ "refs": string[] }`（单次上限 64 条，仅匹配 `^[A-Za-z_][A-Za-z0-9_]*$`） | `Record<string, CredentialInfo>` |
| `credentials/set` | unary | `{ "ref": string, "value": string }` | `void` |
| `credentials/unset` | unary | `{ "ref": string }` | `void` |
| `agentPresets/list` | unary | `{}` | `{ presets: [{ id, isDefault, name?, description?, broken? }] }` |
| `agentPresets/read` | unary | `{ "agentPreset": string }` | `{ agentPreset, content, name?, description? }` |
| `agentPresets/composed` | unary | `{ "agentId": SessionId }` | `string \| null` |
| `agentPresets/select` | unary | `{ "agentId": SessionId, "agentPreset": string }` | `string` |

### 7.6 `pluginInventory`、`pluginManager`、`pluginMarket` 与 `mcpManager`

| Endpoint | 模式 | `payload.args` | 返回值 / 流帧 |
| :--- | :--- | :--- | :--- |
| `pluginInventory/list` | unary | `{}` | `{ managementAvailable?, entries: PluginInventoryEntry[], agentPresets? }` |
| `pluginManager/listPlugins` | unary | `{}` | `PluginEntryInfo[]`（主键字段名为 `entryId`） |
| `pluginManager/listBundles` | unary | `{ "options"?: { "names"?: string[] } }` | `BundleInfo[]` |
| `pluginManager/readBundleDetail` | unary | `{ "name", "language", "options"? }` | `BundleDetail` |
| `pluginManager/registries` | unary | `{}` | `{ registry, fallbackRegistries, resolved }` |
| `pluginManager/inspect` | unary | `{ "spec": string, "options"?: { "registry"? } }` | `PluginSpecInspection` |
| `pluginManager/installBundle` | unary | `{ "spec": string, "options"?: InstallBundleOptions }` | `ChangeResult` |
| `pluginManager/waitForInstall` | unary | `{ "requestId": string }` | `ChangeResult \| null` |
| `pluginManager/cancelInstall` | unary | `{ "requestId": string }` | `PluginInstallCancellation` |
| `pluginManager/setBundleEnabled` | unary | `{ "name": string, "enabled": boolean }` | `ChangeResult` |
| `pluginManager/setPluginEnabled` | unary | `{ "id": string, "enabled": boolean }` | `ChangeResult` |
| `pluginManager/removeBundle` | unary | `{ "name": string }` | `ChangeResult` |
| `pluginManager/listVersions` | unary | `{ "name": string, "options"? }` | `PluginVersionList` |
| `pluginManager/updateBundle` | unary | `{ "name": string, "version": string, "options"? }` | `PluginUpdateResult` |
| `pluginMarket/listIndexes` | unary | `{}` | `MarketIndexSummary[]` |
| `pluginMarket/search` | unary | `{ "url": string, "query": MarketQuery }` | `MarketSearchResult` |
| `pluginMarket/readEntryDetail` | unary | `{ "url": string, "id": string, "language": string }` | `MarketEntryDetail` |
| `mcpManager/watch` | stream | `{}` | `McpManagedServerView[]`（全量快照推送） |
| `mcpManager/restart` | unary | `{ "name": string }` | `void` |
| `mcpManager/probe` | unary | `{ "name": string }` | `McpProbeResult` |

### 7.7 `terminal` 与 `job` 命名空间

| Endpoint | 模式 | `payload.args` | 返回值 / 流帧 |
| :--- | :--- | :--- | :--- |
| `terminal/environment` | unary | `{ "agentId": SessionId }` | `TerminalEnvironment` |
| `terminal/shells` | unary | `{ "agentId": SessionId }` | `TerminalShell[]` |
| `terminal/list` | unary | `{ "sessionId": SessionId }` | `WebTerminalInfo[]` |
| `terminal/create` | unary | `{ "agentId": SessionId, "request": { "id", "cols", "rows", "shellPath"? } }` | `WebTerminalInfo` |
| `terminal/watch` | stream | `{ "sessionId": SessionId }` | `WebTerminalInfo[]` |
| `terminal/retain` | stream | `{ "sessionId": SessionId, "id": WebTerminalId }` | `{ type: "retained" }` |
| `terminal/attach` | **双向 stream** | `{ "agentId": SessionId, "id": WebTerminalId }` | 上行 `TerminalInput`（`write`/`resize`），下行 `TerminalFrame`（`snapshot`/`output`/`state`/`ack`） |
| `terminal/rename` | unary | `{ "agentId": SessionId, "id", "title" }` | `void` |
| `terminal/handBack` | unary | `{ "agentId": SessionId, "id", "confirmed": boolean }` | `"returned" \| "needs-confirmation" \| "unavailable"` |
| `terminal/close` | unary | `{ "agentId": SessionId, "id" }` | `void` |
| `job/list` | stream | `{ "request": { "sessionId": SessionId } }` | `{ type: "rows", jobs: JobView[] }` |
| `job/follow` | stream | `{ "request": { "sessionId"?, "jobId", "from"? } }` | `JobFollowFrame`（`opened` -> `output` -> `status`） |
| `job/kill` | unary | `{ "request": { "sessionId", "jobId" } }` | `{ outcome: "requested" \| "already-finished" }` |

### 7.8 `permissionPresets`、`commands`、引用补全、`goals` 与 `messageFeedback`

> 以下带 `agentId` 的端点要求目标会话存在活跃 Agent（客户端打开 `session/follow` 时传 `activate: true` 即可激活）。

| Endpoint | 模式 | `payload.args` | 返回值 |
| :--- | :--- | :--- | :--- |
| `permissionPresets/catalog` | unary | `{}` | `{ defaultPreset, options: [{ value, label, description, ... }] }` |
| `permissionPresets/set` | unary | `{ "agentId": SessionId, "preset": string }` | `PermissionSelection` |
| `commands/list` | unary | `{ "agentId": SessionId }` | `CommandDescriptor[]` |
| `commands/execute` | unary | `{ "agentId": SessionId, "request": { "name", "args", "attachments"? } }` | `CommandExecution` |
| `fileReferences/list` | unary | `{ "agentId": SessionId, "query": string, "limit"?: number }` | `FileReferenceCandidate[]` |
| `sessionReferenceResolver/candidates` | unary | `{ "agentId": SessionId, "query": string, "limit"?: number }` | `SessionReferenceMentionCandidate[]` |
| `goals/get` | unary | `{ "agentId": SessionId }` | `GoalView \| null` |
| `goals/create` | unary | `{ "agentId": SessionId, "request": { "objective", "maxGoalRounds"? } }` | `GoalView` |
| `goals/edit` | unary | `{ "agentId": SessionId, "request": { "expected", "objective"?, "maxGoalRounds"? } }` | `GoalView` |
| `goals/pause` / `resume` / `complete` / `clear` | unary | `{ "agentId": SessionId, "expected": { "id", "revision" } }` | `GoalView` / `void` |
| `messageFeedback/list` | unary | `{ "sessionId": SessionId }` | `{ ok, value?: MessageFeedbackItem[] }` |
| `messageFeedback/put` | unary | `{ "request": { "sessionId", "messageId", "rating": "up" \| "down", "note"?, "category"?, "ifVersion"? } }` | `{ ok, value?: MessageFeedbackItem, error? }` |
| `messageFeedback/delete` | unary | `{ "request": { "sessionId", "messageId", "ifVersion"? } }` | `{ ok, error? }` |

### 7.9 `schedule`、`subagents` 与 `agentTeams`

| Endpoint | 模式 | `payload.args` | 返回值 |
| :--- | :--- | :--- | :--- |
| `schedule/deliveryLimits` | unary | `{}` | `{ newSessionIntervalSeconds: number }` |
| `schedule/catalog` | unary | `{}` | `ScheduleCatalogEntry[]`（响应字段为 camelCase：`afterSeconds`、`everySeconds`、`timeZone`、`scheduledAt`、`involvedSessionIds`、`updatedAt`、`lastDelivery`） |
| `schedule/list` | unary | `{ "request"?: { "status"?, "kind"?, "limit"? } }` | `ScheduleListResult` |
| `schedule/view` | unary | `{ "request": { "id": string } }` | `ScheduleCatalogEntry` 或 `{ code: "schedule_not_found" }` |
| `schedule/create` | unary | `{ "request": { "title", "prompt", "timing", "target"? } }`（**注意 `timing` 输入键为 snake_case**：`after_seconds`、`every_seconds`、`time_zone`） | `ScheduleCatalogEntry` |
| `schedule/edit` | unary | `{ "request": { "action": "update" \| "delete", "id", "patch"?, "expectedUpdatedAt"? } }` | 更新后的条目或 `{ deleted: true }` |
| `schedule/run` | unary | `{ "request": { "id": string } }` | 投递回执 JSON |
| `schedule/history` | unary | `{ "request": { "id": string, "limit": number, "before"? } }` | `ScheduleDeliveryHistoryPage` |
| `schedule/deleteInactive` | unary | `{}` | `{ deleted: number }` |
| `subagents/prompt` | unary | `{ "request": { "requestId", "childSessionId", "delivery": "queue" \| "steer", "content": PromptContentPart[], "clientTimeZone"? } }` | `{ messageId: string }` |
| `subagents/interruptByUser` | unary | `{ "childSessionId": SessionId }` | `{ accepted: true }` |
| `subagents/selectModelByUser` | unary | `{ "request": { "childSessionId", "provider", "model", "reasoningEffort"? } }` | `{ selected: ModelSelection }` |
| `agentTeams/setEnabled` | unary | `{ "agentId": SessionId, "enabled": boolean }` | `void` |

### 7.10 `rewind`、`sidechat` 与 API Server 扩展 HTTP 路由

| Endpoint | 模式 | `payload.args` / HTTP Body | 返回值 |
| :--- | :--- | :--- | :--- |
| `rewind/rewind` | unary | `{ "sessionId": SessionId, "retractedUserMessageId": string }` | `{ newSessionId: SessionId, sourceArchived: boolean }` |
| `sidechat/fork` | unary | `{ "sessionId": SessionId, "titlePrefix"?: string }` | `{ sessionId: SessionId }` |
| `sidechat/archiveUnused` | unary | `{ "sessionId": SessionId }` | `{ archived: boolean }` |
| `POST /api/workspace.clone` | HTTP JSON（需鉴权） | `{ "url", "parentDir"?, "directoryName"?, "branch"?, "depth"? }` | `{ path, directoryName, branch?, output }`（越界/非法协议返回 `400`，目标已存在返回 `409`） |
| `GET /api/ops/status` | HTTP JSON（需鉴权、只读） | — | `{ generatedAt, readOnly: true, server, dataDisk, workspacesDisk, backups, tokens, audit, capabilities }`（含 `lsp`/`browserUse`/`imConnector`/`toolchains` 布尔能力状态，零明文 Token/哈希/Cookie 泄漏） |
| `GET /api/notifications/config` | HTTP JSON（需鉴权） | — | `{ config: { version, enabled, minTurnSeconds, events, webhooks[] (secretSet脱敏) }, webPush: { publicKey, subject, subscriptions[] } }` |
| `PUT /api/notifications/config` | HTTP JSON（需鉴权） | `{ "enabled", "minTurnSeconds", "events", "webhooks": [{ id, name, kind, enabled, url, chatId?, secret?, clearSecret? }] }` | 更新后的脱敏 `{ config, webPush }`（非 HTTPS 或内网 SSRF 地址返回 `400`） |
| `POST /api/notifications/test` | HTTP JSON（需鉴权） | `{ "webhookId"?, "includeWebPush"?: boolean }` | `{ webhooks: DeliveryOutcome[], webPush: DeliveryOutcome[] }` |
| `GET /api/push/vapid-public-key` | HTTP JSON（需鉴权） | — | `{ publicKey: "<87-char-base64url>", subject: string }` |
| `POST /api/push/subscribe` | HTTP JSON（需鉴权） | `{ "endpoint": "https://...", "keys": { "p256dh", "auth" }, "label"? }` | `{ ok: true, id, subscriptions[] }` |
| `DELETE /api/push/subscribe` | HTTP JSON（需鉴权） | `{ "id"? \| "endpoint"? }` | `{ ok: true, subscriptions[] }` |
| `POST /api/push/test` | HTTP JSON（需鉴权） | `{ "subscriptionId"? }` | `{ results: DeliveryOutcome[] }` |
| `GET /api/git/status` | HTTP JSON（需鉴权、只读） | Query `path`（严格限定于 `DSH_WORKSPACE_ROOT` 内） | `{ isGitRepo, repoRoot?, branch?, oid?, upstream?, ahead, behind, detached, clean, staged[], unstaged[], untracked[], truncated }` |
| `GET /api/git/branches` | HTTP JSON（需鉴权、只读） | Query `path` | `{ isGitRepo, repoRoot?, current?, locals[], remotes[], tags[] }` |
| `GET /api/git/graph` | HTTP JSON（需鉴权、只读） | Query `path`, `branch?`, `limit?` (1..200), `skip?`, `search?` | `{ isGitRepo, repoRoot?, headOid?, commits[{ oid, shortOid, parents[], authorName, authorEmail, timestamp, subject, refs[] }], hasMore }` |
| `GET /api/git/commit` | HTTP JSON（需鉴权、只读） | Query `path`, `sha` | `{ repoRoot, commit, files[{ path, oldPath?, status, additions, deletions, binary }], totalFiles, truncated }` |
| `GET /api/git/diff` | HTTP JSON（需鉴权、只读） | Query `path`, `scope` (`commit`\|`staged`\|`unstaged`), `sha?`, `file?`, `context?` | `{ repoRoot, scope, sha?, truncated, files[{ path, oldPath?, status, binary, additions, deletions, hunks[] }] }` |

### 7.11 `forgePanel` 命名空间（`DSH_ENABLE_FORGE=1` 可选挂载，纯 Host `client-ui-forge`）

| Endpoint | 模式 | `payload.args` | 返回值 / 流帧 |
| :--- | :--- | :--- | :--- |
| `forgePanel/providerHosts` | stream | `{}` | `{ providers: [{ forge, hosts[] }] }` |
| `forgePanel/reviewLists` | stream | `{ "query": { "repository": null \| { host, owner, name }, "states": string[], "order": "updated"\|"newest"\|"oldest", "author": string \| null } }` | `{ hosts: ForgeReviewHost[], reading: boolean }` |
| `forgePanel/reviewCount` | stream | `{}` | `{ reviewRequested: number \| null }` |
| `forgePanel/reviewChangeRequest` | stream | `{ "url": string }` | `{ url, ref, forge, update, snapshot, reviewRevision }` |
| `forgePanel/hostReadiness` | unary | `{ "forge": string, "host": string }` | `{ state, message, signIn: { command } \| null }` |
| `forgePanel/reviewRefresh` / `reviewPoll` | unary | `{}` / `{ "url": string }` | `void` |
| `forgePanel/reviewDescription` / `reviewActivity` / `reviewCommits` | unary | `{ "url": string }` | `ChangeRequestDescription` / `ChangeRequestActivity \| null` / `ForgeCommitList \| null` |
| `forgePanel/reviewDiff` | unary | `{ "url": string, "commits": ForgeChangeCommits \| null }` | `ForgeChangeRequestDiff` |
| `forgePanel/reviewChecks` / `reviewThreads` | unary | `{ "url", "headSha" }` / `{ "url", "headSha", "fresh": boolean }` | `ChangeRequestSnapshot` / `ForgeReviewData` |
| `forgePanel/reviewComment` | unary | `{ "url": string, "body": string }` | `void` |
| `forgePanel/reviewThreadWrite` / `reviewSubmit` | unary | `{ "url", "write": ForgeReviewWrite }` / `{ "url", "request": ForgeReviewRequest }` | `ForgeReviewWriteResult` / `ForgeReviewResult` |
| `forgePanel/reviewChangeState` / `reviewMerge` / `reviewSetAutoMerge` / `reviewRerunChecks` / `reviewUpdateBranch` | unary | 参见 `dsh-client-rs` `forge_review_*` 方法精确签名 | `void` |

### 7.12 `imConnector` 命名空间（`DSH_ENABLE_IM=1` 可选挂载，纯 Host `client-ui-im-connector`）

> 密钥（`secret`）仅写入 Host 凭据库，所有查询与流帧永不返回明文密钥；错误码归类为 `imConnector/{configuration,conflict,not-found,unavailable,provision-failed}`。

| Endpoint | 模式 | `payload.args` | 返回值 / 流帧 |
| :--- | :--- | :--- | :--- |
| `imConnector/watch` | stream | `{}` | `{ platforms: string[], bots: ImBotView[] }`（全量快照推送，零轮询） |
| `imConnector/provision` | stream | `{ "request": { "platform", "label", "options"?, "enabled"?, "access", "admitOwner" } }` | `{ kind: "notice", message, url?, code? }` → `{ kind: "created", bot: ImBotView }` |
| `imConnector/create` | unary | `{ "request": { "platform", "label", "appId", "secret", "options"?, "enabled"?, "access" } }` | `ImBotView` |
| `imConnector/update` | unary | `{ "id": ImBotId, "patch": { "label"?, "options"?, "enabled"?, "access"? } }` | `ImBotView` |
| `imConnector/setSecret` | unary | `{ "id": ImBotId, "secret": string }` | `void` |
| `imConnector/removeBot` | unary | `{ "id": ImBotId }` | `void` |
| `imConnector/check` | unary | `{ "id": ImBotId }` | `{ kind: "ready" } \| { kind: "incomplete", issues: ImBotIssueView[] } \| { kind: "unknown", error }` |

### 7.13 `sessionAutoResume` 与 `cotTranslation`（`DSH_ENABLE_EXPERIMENTAL=1` 可选挂载）

| Endpoint | 模式 | `payload.args` | 返回值 / 流帧 |
| :--- | :--- | :--- | :--- |
| `sessionAutoResume/watch` | stream | `{}` | `{ previousRun: "settled"\|"unsettled", selectionLimit, items: SessionAutoResumeItem[], earlierRuns: SessionAutoResumeEarlierRun[] }` |
| `sessionAutoResume/decide` | unary | `{ "decision": { "resume": SessionId[], "dismiss": SessionId[], "acknowledge"?: RunId[] } }` | `void` |
| `cotTranslation/limits` | unary | `{}` | `{ maxTextChars: number, preferences: { provider, targetLanguage }, availableProviders: string[] }` |
| `cotTranslation/translate` | unary | `{ "request": { "text", "targetLanguage", "sourceLanguage"?, "provider"?, "sessionId"? } }` | `string`（译文；服务端保留原始会话文本不变） |

### 7.14 `execHostOption` 命名空间（`DSH_ENABLE_EXEC_HOST=1` 可选挂载，纯 Host `client-ui-exec-host`）

| Endpoint | 模式 | `payload.args` | 返回值 |
| :--- | :--- | :--- | :--- |
| `execHostOption/state` | unary | `{ "sessionId": SessionId }` | `{ hosts: [{ handle, displayName }], selection: { host, cwd } \| null }` |
| `execHostOption/listDirectories` | unary | `{ "handle": string, "path"?: string }` | `{ path, root, home, crumbs: ExecHostOptionDirectory[], directories: ExecHostOptionDirectory[], truncated }` |
| `execHostOption/setSelection` | unary | `{ "sessionId": SessionId, "handle": string, "cwd": string }` | `{ host, cwd }` |
| `execHostOption/clearSelection` | unary | `{ "sessionId": SessionId }` | `void`（切回服务端本机执行） |

### 7.15 会话接力与 60s 单次配对路由（`session-handoff`，默认挂载于 `api-server.patch.yml`）

> 所有 `/api/handoff/*` 读写端点均受 `static-token-auth` 鉴权保护（`auth: 'required'`），仅 `/api/handoff/redeem` 显式设为 `auth: 'none'` 并施加 IP 滑动窗口限流（10 次/分钟）、恒定时间 SHA-256 摘要比对与严格单次消费；二维码与深链（`dsh://pair?server=<url>&code=<code>&handoff=<id>`）绝不携带永久 Token。

| Endpoint | 模式 | 请求 Body / 路径参数 | 返回值 |
| :--- | :--- | :--- | :--- |
| `POST /api/handoff/publish` | HTTP JSON（需鉴权） | `{ "sessionId", "title"?, "nodeId"?, "nodeName"?, "sourceDevice"?, "workspacePath"?, "ttlSeconds"? (60..3600, 默认 600), "notify"?: boolean }` | `{ ok: true, handoff: { id, sessionId, title, nodeId, nodeName, sourceDevice, workspacePath, createdAt, expiresAt } }`；可选发出 `dsh-handoff/published` 通知中继 |
| `GET /api/handoff/active` | HTTP JSON（需鉴权） | — | `{ ok: true, handoffs: HandoffRecord[] }`（按创建时间倒序，自动清理过期记录） |
| `DELETE /api/handoff/:id` | HTTP JSON（需鉴权） | 路径参数 `:id`（`ho_<hex>`） | `{ ok: true, deleted: boolean }` |
| `POST /api/handoff/pair-code` | HTTP JSON（需鉴权） | `{ "label"?, "handoffId"?, "ttlSeconds"? (15..300, 默认 60) }` | `{ ok: true, code, label, handoffId, ttlSeconds, expiresAt }`（服务端仅存 `code` 的 SHA-256 摘要） |
| `POST /api/handoff/redeem` | HTTP JSON（匿名 + 限流） | `{ "code", "deviceLabel"? }` | `{ ok: true, tokenId, label, bearerToken, handoff }`（立即销毁配对码，生成 `dsh_pair_*` 可独立吊销设备 Token 并以 `0600` 原子写入 `auth-tokens.json` SHA-256 摘要；重复消费返回 `401`） |

### 7.16 出站 WSS 桌面远程控制桥接（`desktop-bridge`，`DSH_ENABLE_BRIDGE=1` 默认启用）

> 零第三方依赖纯 Node RFC 6455 实现；Mac 本机 Agent 仍严格绑定 `127.0.0.1:23081`，由 `desktop-bridge-agent.mjs` 主动出站连入云端 `/api/bridge/agent`；转发 HTTP 时剥离客户端 `Authorization` / `Cookie` / `Host` 头并阻止 `..` 路径穿越；`dsh-client-rs` 通过 `ConnectionConfig::for_bridge_node` 透明复写 HTTP 前缀与 WS Mux 端点，零改动复用全部 100+ Typert RPC 与 `/api/remote.mux` 流。

| Endpoint | 模式 | 鉴权与参数 | 行为与返回值 |
| :--- | :--- | :--- | :--- |
| `UPGRADE /api/bridge/agent` | WebSocket（需鉴权） | Query `nodeId`, `name`?, `platform`?, `workspace`?, `expiresAt`? | 桌面出站守护进程隧道；支持 `hello`/`welcome`、心跳 Ping/Pong、同 `nodeId` 单活无缝替换、断线自动摘除并清理挂起请求与下游 WS |
| `GET /api/bridge/nodes` | HTTP JSON（需鉴权） | — | `{ ok: true, nodes: [{ nodeId, name, platform, workspace, connectedAt, lastSeenAt, expiresAt, activeStreams }] }`（脱敏只读） |
| `ANY /api/bridge/proxy/:nodeId/*` | HTTP 透明代理（需鉴权） | 路径前缀 `/api/bridge/proxy/<nodeId>/<innerPath>` | 将 JSON RPC、Multipart 二进制、`POST /api/file-upload`、`/api/git/*`、`/api/changes.*` 与 `/healthz` 封装为隧道帧转发至桌面回环 Agent；节点离线返回 `503` |
| `UPGRADE /api/bridge/mux` | WebSocket（需鉴权） | Query `node=<nodeId>` | 为手机 / Web 客户端建立透明 `/api/remote.mux` 双向帧中继（兼容原生 Bearer 与同源 Cookie）；节点离线时返回 `503` 或关闭连接（`1012`） |
