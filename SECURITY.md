# Security and privacy

DeskYield runs in a trusted local desktop account. Use a separate environment for untrusted code. A scheduler, process label or CPU limit provides no sandbox.

## Reporting a problem

Use GitHub's private vulnerability reporting facility if enabled. Otherwise open an issue asking a maintainer for a private contact channel. Omit sensitive details from the public request. Never post real agent transcripts, tokens, user paths, registry contents, local databases or screenshots with personal details.

## Privileges and data flow

- Desktop IPC is available to the bundled local Tauri window. There is no web control server or arbitrary command launcher in the release. The development bridge is a separate standard I/O example. Detection plugins are data-only. They cannot add control or cleanup authority.
- Windows creation tracking is off by default. The optional elevated helper with the same executable path validates the pipe server, account and desktop session. It emits filtered creation events, eligible executable-use hints and health counters through a one-way local pipe. A separate event signals that the collector should finish draining and stop. The desktop checks the actual helper PID. Neither the desktop nor an agent has to run as administrator.
- Supported client processes are checked for known entry points. Matching conversation identifiers and working directories are extracted at ordinary desktop privilege. The product does not persist environment blocks, prompts or shell command lines. Session lookup uses known ID fields. Relative registry paths remain read-only. A usage hint can flag a previously recorded object as shared and cannot create a new inventory entry. File paths, hashed registry value names, sizes, process names and conversation identifiers can still be personal data. Keep the local databases private.
- Native session import only runs on a selected file in a supported conversation store. Successful creation, content, location and file timestamps are checked. An ID or a nearby timestamp alone cannot establish creation. A hostile local program could forge transcripts, process names or timestamps.
- Client build settings require a separate preview and native confirmation. DeskYield checks the file revision again, refuses to merge a conflicting environment map and avoids global environment changes. Back up client settings and avoid editing them concurrently.

## Resource controls and cleanup

- Windows control requests use an eligible process in the current tree. The backend checks the PID, process creation time, protected names, critical flag, account and desktop session. A user-confirmed forced stop can lose work. Automatic guard never terminates a process.
- Closing to the tray keeps monitoring active. Use **Release all** before quitting if you want to check restoration. Normal exit requests restoration. A non-elevated recovery process holds limited duplicate handles while controls are active. It can try to undo remaining changes after controller loss. The controller also checks for helper loss. Simultaneous failures, competing software or an OS refusal can prevent restoration. CPU job membership can outlive the limit and can be inherited by future children.
- Holding renames the verified file or eligible user registry leaf. Deletion requires a second action on held items. Recovery refuses to overwrite an occupied destination. Shared dependencies can be needed by other projects even when their creator is known.
- On Windows, key deletion uses the verified [open registry handle](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wdm/nf-wdm-zwdeletekey). A same-name replacement does not inherit the old approval. Missing hives and unknown values block direct removal.
- Keep backups. Resolve held items before moving a portable folder, removing local data or uninstalling. See [creation evidence and recovery](docs/attribution.md).

## Updates and local data

- The Windows version check sends a user-initiated request to the public GitHub releases API. No client inventories, file names or session identifiers are included. The GitHub button opens a fixed release-page URL in the default browser. The app does not execute release assets.
- Preview packages are unsigned. Obtain both the build and its digest list from a trusted release page. A matching checksum can identify a damaged or mismatched download. It does not authenticate the publisher.
- Frame-time CSVs are processed locally in a short-lived worker. The app holds the resulting summaries only while the comparison page is open.
- Keep diagnostics, local paths, screenshots and performance results private. Review the pinned dependency graph for the target platform before distributing a build.

## Cross-platform dependencies

Recheck these upstream maintenance notices before distributing additional desktop targets. The lockfile includes [paste](https://rustsec.org/advisories/RUSTSEC-2024-0436.html), [zbus_names](https://rustsec.org/advisories/RUSTSEC-2026-0371.html), [zvariant](https://rustsec.org/advisories/RUSTSEC-2026-0370.html) and [zvariant_derive](https://rustsec.org/advisories/RUSTSEC-2026-0372.html). None is in the Windows x64 release build graph for this candidate.
