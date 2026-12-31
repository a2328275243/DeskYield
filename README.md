<p align="center"><img src="public/mark.png" width="68" alt="DeskYield"></p>

# DeskYield

**See which coding agents are using your PC, protect foreground work and trace the files they create.** Keep using your existing clients. DeskYield monitors their local processes, helps background builds yield under pressure and shows the evidence behind each cleanup decision.

[Download for Windows 11 x64](https://github.com/a2328275243/DeskYield/releases/tag/v1.0.0-rc.7) · [简体中文](README.zh-CN.md) · [Client coverage](docs/compatibility.md) · [Security and privacy](SECURITY.md)

![DeskYield overview with sample clients and usage history](docs/assets/preview-en.png)

*The preview uses synthetic data. The desktop application displays local observations.*

## Get started

1. Download **1.0.0-rc.7** and `SHA256SUMS.txt` from the release page. This candidate is unsigned. Compare the result of `Get-FileHash -Algorithm SHA256 <file>` in PowerShell to the corresponding line before running it.
2. Run the per-user installer or unpack the ZIP into a writable folder. The desktop uses WebView2. The portable scripts store data in the adjacent `DeskYieldData` directory. Running `DeskYield.exe` directly uses the system application data directory.
3. Open **DeskYield-Portable.cmd** for the full view or **DeskYield-Tray.cmd** for a lightweight start. Hover over the tray icon for aggregate agent CPU, memory and available RAM. Click it to reopen Overview.
4. Start work in your usual AI client. The process tree shows CPU, memory, elapsed time, listening ports and historical trends. Expand an entry to distinguish a process from its descendants.

One instance runs at a time. Resolve held items, back up your data and quit the current instance before moving a portable directory or upgrading. Update checks only request public GitHub release metadata when you select **Check for updates**. Downloads and installation are manual.

## Resource controls

First launch is monitor-only. Select **Enable guard** on Windows to permit automatic adjustments. **Scheduling** explains each decision. Automatic pacing applies to identified compiler and test workers below an eligible CLI. Conversation hosts, active foreground work and generic shells are protected from automatic pacing.

| Situation | Behavior |
| --- | --- |
| Several agent builds compete | Assign priority slots across agent trees before allocating extra slots to one tree. Rotate competing trees about every 30 seconds. Within each tree, choose earlier arrivals or smaller working sets, promoting workers waiting over two minutes. Excess workers stay runnable. |
| Available RAM or commit headroom falls | Watch both trends, apply a mode-dependent reserve and reduce eligible worker or page priority. Larger workers can receive bounded working-set limits. |
| Heavy paging or no visible progress | Attempt to release limits when paging spikes, CPU progress collapses with paging, or no CPU or I/O progress is visible for about eight seconds. Repeated incidents extend the cooldown up to five minutes. |
| A game or meeting takes focus | Match application rules first, then use fullscreen and idle state. Selecting a profile manually overrides automatic mode. |
| A process needs manual attention | Set an individual CPU or resident-memory limit. Review the identity before ending a process. A forced stop can interrupt a session and lose unsaved work. |
| You need to undo controls | Release all from the tray or emergency panel. The controller disables guard before saving preferences. A separate, short-lived helper attempts restoration if the controller exits unexpectedly. |
| Future builds start too many workers | Preview a reversible client-specific parallelism setting for Codex or Claude Code under Rules. It requires a separate native confirmation. |

The guard never automatically kills or suspends an agent. Process details show working set and private commit separately when Windows exposes both counters. Do not add them together. A working-set limit controls resident pages. Committed memory can remain high. Windows CPU caps use cycle budgets and can be inherited by future children. Tight caps can increase completion time. Network interruptions, exhausted system commit and client-specific deadlines can still interrupt work.

Windows hard working-set limits set outside DeskYield appear separately in process details. Automatic guard leaves those limits in place. If another program changes a quota, DeskYield preserves that program's change. Limits below 64 MiB disable further tightening.

If DeskYield switched a process from a soft to a hard limit and another writer subsequently lowered the number while keeping hard enforcement, **Restore soft limit** may appear for five minutes. Confirm separately to keep the current numeric target while letting Windows exceed it. A changed process or quota invalidates the confirmation. Leave the hard limit in place if you set it intentionally elsewhere.

## What did this conversation install?

Start optional creation tracking in **Agent artifacts**. Only the read-only Windows collector requests elevation. You can also import supported native Codex and Claude Code creation receipts without elevation.

- A session opened in project A can run a command in project B and install a package in a global directory. The receipt separately shows the client, session ID, verified workspace, execution project and destination. Missing session evidence leaves the workspace unverified.
- **Project footprint** counts verified file lengths, allocated disk space and registry value bytes separately. It distinguishes outside installations, held files and observed use by multiple projects. A package manifest can group existing receipts. Every counted file needs its own evidence.
- **Find moved files** checks the previous file ID and metadata on the same Windows volume. Review the new location before deciding what to do. A stale selection cannot authorize an operation at a new path.
- **Keep** leaves the original in place. **Set aside** renames a verified item within its original directory or registry parent. It still occupies storage and dependent projects may stop working. Restore refuses to overwrite existing items. Permanent deletion requires another confirmation on a held item.
- Known shared items, unresolved registry roots and unverified key contents are protected. Use the system app manager for registered products. There is no recursive cleanup or general installed-software scan.

Capture can miss earlier installations, short-lived actors, writes by a separate system service and atomic renames. A creation record cannot establish that no other project depends on a tool. [Detailed attribution and recovery rules](docs/attribution.md) · [Detection plugins](docs/plugins.md)

## DeskYield's own footprint

On a fresh Windows profile with a working tray, minimizing Overview, Process tree or Scheduling releases the WebView by default. Monitoring continues. Forms, searches, dialogs and active benchmarks keep their view. Use Settings to change this preference or inspect the controller's CPU and private memory. Save edits before closing a window.

With no active limits or guard, a tray-only controller samples about every ten seconds. The visible view updates about every two seconds. History is buffered for about a minute and retained for roughly a day. A sudden loss of power can lose the latest batch.

**Benchmark** compares two runs of a fixed CPU workload. The optional foreground scene measures frame callbacks inside the desktop view. To compare actual game captures, import matching frame-time CSVs from the same game, scene and graphics settings. The comparison reports average FPS, 1% low, p95, p99 and the percentage of long frames. CSVs stay in local memory.

## Build from source

Use Node.js 22.12 or newer, Rust 1.100 or newer and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform.

```sh
npm ci
npm run desktop
```

Build Windows packages with `npm run bundle -- --bundles nsis`, then `pwsh -File scripts/package-windows.ps1`. Outputs go to `artifacts/v1.0.0-rc.7`. This release distributes Windows 11 x64 packages. Linux core tests run in an isolated VM. macOS coverage is limited to a core cross-check.

[Verification guide](docs/verification.md) · [Contributing](CONTRIBUTING.md) · [MIT license](LICENSE)
