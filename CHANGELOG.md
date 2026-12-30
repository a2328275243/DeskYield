# Release notes

## 1.0.0-rc.2

### Work in your existing agent

- Removed the task creator, arbitrary command IPC and launch queue. Existing clients and their workers appear automatically.
- Added priority slots for running build and test workers. Workers stay runnable. Waiting workers receive preference after two minutes. Foreground applications, conversation hosts and generic shells stay outside automatic pacing.
- Added a local memory forecast, commit headroom, pressure recovery and a progress watchdog. A paging surge, missing counters or sustained inactivity requests relaxation of the affected working-set policy.
- Added a preview and separate confirmation for supported Codex and Claude Code build settings. Changes can limit future Cargo, CMake, CTest and Rayon parallelism.
- Added optional Windows CPU and resident-memory controls, release-all and exact process selection for emergency stop.

### See the evidence

- Separated conversation workspace, execution project and actual installation path. Added support for DeepSeek Harness session metadata and more Chinese agent entry points.
- Filtered overwrite events, reopened registry keys and unverified process branches. Kept relative registry names read-only unless an exact creation and matching full native name can be joined.
- Added a paged creation ledger, explicit holds and recovery checks. The controller remains available while the receipt worker imports records.
- Stream full-day history from a read-only snapshot. Validate imported files once more before storing them. Recheck and delete registry leaves via the same handle.
- Count independently verified files against a supported Python RECORD. Unattributed files never enter the action list.
- Reduced tray activity. Minimizing requests a lower WebView2 memory target. Closing the window destroys the renderer and reopening recreates it on demand.

### Installation and maintenance

- Clean up the installer location on normal removal only when the saved folder still matches. Keep user data and the state of an in-place update.
- Updated the cross-platform dependency lockfile. Read the [remaining upstream maintenance notices](SECURITY.md#dependency-review).

This candidate targets Windows 11 x64. The installer and portable ZIP are unsigned. See [compatibility](docs/compatibility.md) and [verification](docs/verification.md) for limits and test scope.
