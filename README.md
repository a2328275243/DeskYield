<p align="center"><img src="public/mark.png" width="68" alt="DeskYield"></p>

# DeskYield

**Keep coding agents running while you use your PC.** DeskYield shows which processes belong to an agent, makes background builds yield under pressure, and tracks which conversation created a file or tool.

[简体中文](README.zh-CN.md) · [Windows downloads](https://github.com/a2328275243/DeskYield/releases/tag/v1.0.0-rc.2) · [Client support](docs/compatibility.md) · [Verification](docs/verification.md)

Windows 11 x64 release candidate · Rust, Tauri 2 and React · MIT

![DeskYield overview with sample clients and usage history](docs/assets/preview-en.png)

*The screenshot uses synthetic data in the desktop interface. See [measurements from a Windows 11 machine](docs/measurements.md) for the actual test results.*

## Start with the clients you already use

1. Install the Windows build, or unpack the portable ZIP in a writable folder. Start **DeskYield-Portable.cmd** for the full interface or **DeskYield-Tray.cmd** for a lightweight tray start. The preview builds are unsigned.
2. Open your usual AI client and work there. **Overview** groups recognized processes into trees. Open a row to distinguish the individual process from its descendants and see local ports.
3. Select **Enable guard** to allow automatic adjustments on Windows. **Scheduling** explains the current pressure, which processes are yielding and which remain untouched. **Release all** turns off automatic guard and requests restoration of the original settings.
4. Use **Agent artifacts** to review creations. Capture is opt-in. A project can install a tool in a completely different directory. The receipt separates its agent, conversation ID, workspace, execution directory and destination.

No cloud account, model key or system-wide service is required. Closing to the tray releases the WebView. Launching again reopens the same controller.

## What the guard does

| Situation | Behavior |
| --- | --- |
| Several agents run builds | Give a configurable number of busy workers priority. Eligible excess workers remain runnable at lower priority. Prefer smaller working sets or earlier arrivals. |
| Memory pressure is rising | Monitor available RAM, system commit headroom and the short-term trend. Reduce the page priority and, for larger eligible workers, apply a bounded resident-memory ceiling. |
| A worker is paging heavily or no progress is visible | Attempt to restore the previous settings and cool down before retrying. A quiet period is never treated as proof of failure. |
| A game or meeting comes to the foreground | Match explicit executable rules first. In automatic mode, fullscreen detection and idle state follow those rules. A manual profile overrides automatic selection. |
| A specific process needs intervention | Select **Manage** to set a Windows CPU cap or a resident-memory ceiling. **End** targets a confirmed PID. Emergency controls start with no selection. |
| A future build could start too many workers | **Rules → Limit build parallelism at the source** previews a reversible client-specific setting for Codex or Claude Code. It requires a separate native confirmation. |

Conversation hosts, generic shells and unknown programs are excluded from automatic worker pacing. The guard never automatically terminates an agent or suspends an entire process tree. An external CPU cap can be inherited by future children. Existing children retain their own policies. Windows may reject a job assignment or working-set request. The interface reports that outcome.

**Resident memory and private commitment differ.** A working-set ceiling controls RAM residency. It cannot force a live program to release its allocations. Lowering build parallelism can reduce peak allocations but can also lengthen a build. A client timeout, an out-of-memory failure or an unavailable upstream service can still interrupt work.

## Creation evidence and cleanup

A monitor match, filename or shared folder cannot establish ownership. Windows capture checks creation events and process lineage. The optional native-session importer requires a successful file addition with matching content. Relative registry key names remain read-only. For a supported Python installation with a verified RECORD, a count such as **5/7** means that five files in the current group have independent creation receipts. The other two are excluded from sizes and cleanup. Unknown session or workspace details stay unverified.

Review the evidence before choosing **Keep** or **Set aside**. Setting aside renames the exact verified item within its original directory. Restore refuses to overwrite another item. Permanent deletion is a separate confirmation. No directory is recursively swept. Registered products should be removed through the system app manager. Keep the local database until you have resolved any held items.

[Attribution and recovery](docs/attribution.md) · [Operating limits](SECURITY.md) · [Detection plugins](docs/plugins.md)

## Build from source

Install Node.js 22.12+ or Node 24 LTS, Rust 1.100+ and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your system. Windows needs a C++ MSVC toolchain, the Windows SDK and WebView2.

```sh
npm ci
npm run desktop
```

Build the Windows installer with `npm run bundle -- --bundles nsis`. For a Windows portable ZIP, run `pwsh -File scripts/package-windows.ps1` after the bundle. Use a native Linux or macOS host to build a desktop package for that platform. The non-Windows builds provide monitoring, forecasting, local receipt import and the fixed benchmark. Kernel capture and control of running processes are Windows features. See the [test matrix](docs/verification.md) for what has actually run.

## Repository map

| Path | Responsibility |
| --- | --- |
| `src-tauri/src/monitor.rs`, `providers.rs` | Process trees, resource counters and client entry points |
| `src-tauri/src/policy.rs` | Memory trend, pressure state and worker priority |
| `src-tauri/src/platform/windows/external/` | Reversible working-set and priority adjustments |
| `src-tauri/src/evidence/` | Event capture, session lookup, independent receipt worker and recovery |
| `src-tauri/src/build_budget.rs` | Optional, confirmed build settings |
| `src/` | English and Simplified Chinese desktop UI |
| `tests/`, `e2e/`, `src-tauri/tests/` | Domain, interface and native checks |

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) before extending process recognition or control.
