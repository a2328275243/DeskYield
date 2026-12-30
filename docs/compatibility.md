# Client and platform coverage · 兼容范围

**Detection, control, attribution and session lookup are separate capabilities.** The app identifies a local client, not the model behind a compatible API. Using a domestic model through another vendor's CLI still shows the CLI's name.

进程识别、资源控制、产物归因和会话归属需要不同证据。下表的“规则”指程序里已有相应实现。只有明确标注实测的项目才在本机用真实客户端或原生会话核对过。

| Client | Detection evidence | Creation and session support |
| --- | --- | --- |
| Codex / Codex Desktop | Windows desktop and CLI tree observed on the test host | Recognized CLI event chain. Active session ID and workspace header tested. Optional successful patch-add receipts. |
| DeepSeek Harness | Installed CLI 0.1.5-rc.3 entry point observed during a local version query. Desktop name rule. | CLI and packaged Node entry rules. Compressed v3 and v4 metadata headers tested locally. `DSH_SESSION_ID` identifies the conversation. The PTY identifier is not used. |
| Claude Code | Native and npm entry rules | CLI chain, supported session metadata and optional successful file-creation receipts. Requires matching client records. |
| Qwen Code / 通义千问 | CLI and current and earlier npm entry-point tests | CLI chain. Workspace lookup requires a matching Qwen session ID and project chat file with a working directory. |
| Kimi Code | Executable and Python module tests | Recognized native CLI layouts. Session lookup requires an exposed ID matching the local metadata and session directory. |
| Tencent CodeBuddy | Executable and npm entry-point tests | CLI chain and conditional ID lookup. The desktop process alone does not establish a file's creator. |
| Qoder / Qoder CN / Lingma | Desktop names and Qoder CLI entry-point tests | Qoder CLI paths and conditional session lookup. A generic IDE terminal does not qualify. |
| TRAE / TRAE CN / SOLO / TRAE CLI | Desktop and CLI name tests | Selected CLI layouts. Session ID is displayed only if present in the tool chain. No generic workspace inference. |
| iFlow CLI | CLI and npm entry-point tests | Selected CLI layouts. Conditional ID display. |
| Gemini CLI, OpenCode, Cursor Agent | Executable and script rules | Selected CLI layouts. OpenCode can resolve a matching local session directory. |
| WorkBuddy, ZCode, CodeGeeX, Baidu Comate, Windsurf, Cline and other editors | Known process names where available | Monitoring coverage. An editor extension without an independent recognizable process can be invisible. No general editor-based creation attribution. |

Not all versions, installation locations, headless daemons or per-vendor timeout policies have been tested. Only well-identified compiler and test workers below a supported CLI are eligible for automatic pacing. Manual Windows controls have separate identity and access checks. JSON detection plugins cannot add cleanup authority.

## Platform matrix

| Capability | Windows 11 x64 | Linux x64 | macOS arm64 |
| --- | --- | --- | --- |
| Desktop package in this release | Installer and portable ZIP | Source build | Source build |
| Process trees, history, memory trend | Native desktop tested | Core executed in a small VM | Core cross-checked |
| Foreground / idle switching | Native APIs | X11 with xprop and xprintidle | App and idle lookup where available |
| External CPU, priority, working set and stop | Windows API, subject to access | Observation only | Observation only |
| Creation events and registry inspection | Optional Windows collector | No | No |
| Selected Codex / Claude receipts | Yes | Supported if birth time is available | Source support |
| Fixed CPU benchmark | Windows Job Object | Process group or delegated cgroup v2 | Process group |

## Upstream references

- [DeepSeek Harness CLI](https://github.com/deepseek-ai/deepseek-harness/tree/master/apps/cli) and [shell context](https://github.com/deepseek-ai/deepseek-harness/tree/master/packages/shell/shell-env).
- [Qwen Code](https://github.com/QwenLM/qwen-code), [Kimi Code sessions](https://github.com/MoonshotAI/kimi-cli/blob/main/docs/en/guides/sessions.md), [TRAE CLI](https://docs.trae.cn/cli_get-started-with-trae-cli?lang=zh), [CodeBuddy Code](https://www.codebuddy.ai/docs/cli/installation) and [Qoder CLI](https://docs.qoder.com/cli/installation).
- [Windows working-set limits](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-setprocessworkingsetsizeex), [job CPU control](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_cpu_rate_control_information) and [registry creation disposition](https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regcreatekeyexw).
