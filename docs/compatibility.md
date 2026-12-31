# Client and platform coverage · 兼容范围

DeskYield recognizes the client that is running. Choosing a different model in that client does not change the process identity. A matching name can enable monitoring. Control, creation tracking and workspace lookup each have additional checks.

界面中的“入口实测”表示已见到真实进程或核对过版本查询的启动入口。它只覆盖下表标注的条件。完整会话、工具创建和工作区归属需要独立证据。模型供应商与正在运行的客户端可能不同。

| Client | Windows coverage | Creation evidence and workspace lookup |
| --- | --- | --- |
| Codex and Codex Desktop | Live CLI and desktop tree | Supported CLI chain. Session ID and workspace lookup. Selected successful patch-add receipts. |
| DeepSeek Harness | CLI 0.1.5-rc.3. Desktop name rule | Selected CLI layouts. Matching conversation ID and compressed v3 or v4 session header. A PTY ID is insufficient. |
| Qwen Code · 通义千问 | CLI 0.34.0 | Supported CLI entry. A matching local chat record with a workspace is required. |
| Kimi Code | Node CLI 2.11.1 and its project index using a synthetic local session. Additional Python and native rules | A matching session index, project catalog and session directory. Legacy layouts require local workspace metadata. |
| Tencent CodeBuddy | CLI 2.192.0 | Supported CLI entry and conditional local session lookup. |
| Qoder CLI | CLI 1.2.7 | Supported CLI entry and conditional local session lookup. |
| Claude Code | Native 2.1.358 | Supported CLI chain, matching local session records and selected successful Write creation receipts. |
| TRAE CLI | Native 0.226.0 | Selected CLI layouts. Session ID only when exposed. |
| iFlow CLI | CLI 0.5.19 | Selected CLI layouts. Workspace lookup needs an exposed session ID and a consistent local project record. |
| Gemini CLI | CLI 0.74.1 | Selected CLI layouts. Session ID only when exposed. |
| OpenCode, Cursor Agent | Detection rules | Selected CLI layouts. OpenCode can match a local session. Cursor Agent creation events can lack workspace context. |
| TRAE, Qoder, Lingma, WorkBuddy, ZCode, CodeGeeX, Comate, Windsurf and other editors | Detection rules | No creation authority from a general editor terminal. Extensions without an independent identifiable process may be invisible. |

The Node-based version queries used Node.js 22.24.0 on Windows x64. iFlow CLI 0.5.19 also printed its version under Node.js 24.17.0 but exited with an error both with and without monitoring. Check your client runtime before using that combination.

Windows 只跟踪可核实的受支持入口。已有进程、客户端更新、权限、安装路径、快捷方式、后台服务和本地记录格式都会影响可见范围。入口实测不代表该客户端的所有安装行为都能捕获。JSON 插件只扩展显示与告警，不能授予清理权限。

## Platform matrix

| Capability | Windows 11 x64 | Linux x64 | macOS arm64 |
| --- | --- | --- | --- |
| Delivery | Unsigned installer and portable ZIP | Source | Source |
| Validation | Desktop and core | Core in an isolated VM | Core cross-check only |
| Process trees, history and forecast | Yes | Core | Core |
| Foreground and idle | Native APIs | X11 tools where available | Local tools where available |
| Existing-process controls | CPU cap, priority, working set, stop with identity and access checks | Monitor only | Monitor only |
| File and registry creation events | Optional collector | No | No |
| Selected native session receipts | Yes | Requires file birth time | Source support |
| Fixed benchmark | Windows Job Object | Private process group or delegated cgroup v2 | Private process group |

## Upstream references

- [DeepSeek Harness CLI](https://github.com/deepseek-ai/deepseek-harness/tree/master/apps/cli) and [shell context](https://github.com/deepseek-ai/deepseek-harness/tree/master/packages/shell/shell-env).
- [Qwen Code](https://github.com/QwenLM/qwen-code), [Kimi Code sessions](https://github.com/MoonshotAI/kimi-cli/blob/main/docs/en/guides/sessions.md), [TRAE CLI](https://docs.trae.cn/cli_get-started-with-trae-cli?lang=zh), [CodeBuddy Code](https://www.codebuddy.ai/docs/cli/installation) and [Qoder CLI](https://docs.qoder.com/cli/installation).
- [Windows working-set limits](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex), [job CPU control](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_cpu_rate_control_information) and [registry creation disposition](https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regcreatekeyexw).
