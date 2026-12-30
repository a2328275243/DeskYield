# Verification guide

[Windows measurements and limitations](measurements.md) · [Client matrix](compatibility.md)

## Platform coverage

| Target | Shipped or checked |
| --- | --- |
| Windows 11 x64 | Primary desktop build, WebView2, tray, process tree, external CPU and resident-memory controls, native receipts and the optional creation collector |
| Linux x64 | Core tests and integration checks executed in an isolated Alpine Linux VM. The desktop interface was not exercised there. A desktop package requires WebKitGTK. |
| macOS arm64 | Non-UI core cross-check. No macOS runtime or signed app was verified. |

The Windows collector is opt-in. Linux and macOS can import supported native session receipts but do not capture the Windows kernel event stream. X11 detection uses xprop and xprintidle where available. Display servers that keep foreground information private can require manual profile selection.

## Local quality checks

From a clean checkout with the prerequisites installed, run the commands below.

```sh
npm ci
npm run check
npm test
npm run build
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-features --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features -- --test-threads=1
cargo build --locked --manifest-path src-tauri/Cargo.toml --no-default-features --example bridge
npm run test:e2e
```

The browser suite uses local Chrome on Windows if installed. For other environments install Playwright's own Chromium with `npx playwright install chromium`. Only the test runner supplies the browser bridge. It talks over standard I/O to an isolated, in-memory Rust engine. The suite never grants capture permissions or controls external processes.

### Windows acceptance

The native tests start disposable child copies of the test program. Tests marked as ignored child fixtures are invoked by their parent tests and must not be run as a batch. The checks cover these behaviors.

- CPU limiting and release on a two-thread child, denial for a stale identity, and exact termination.
- A disposable 288 MiB allocation under resident-memory pressure. Check live heartbeats, a full data readback and restoration of the original quota. All 85 pulses occur under the ceiling. The worker then waits on an input pipe. Check that the watchdog relaxes its quota and both priority classes before sending the continuation signal.
- An emergency-stop batch with a stale or duplicate selection must leave all children alive. A valid selection ends only the two selected test children and leaves the third child responsive.
- A local ephemeral listener, client-specific entry points and stale process rejection. Launcher and generic kill requests must fail deserialization.
- Eight eligible workers, two priority slots, one protected conversation host and admission of the next worker after an exit. This is a policy test. It does not start eight real clients.
- A file moved to the holding area, restored, modified by a different writer and protected from later cleanup.
- A volatile registry fixture under the current account. Unknown values block cleanup. An eligible leaf can be renamed, restored and removed without touching siblings. A separate replay checks creation versus reopen, relative names, object reuse and conflicting hives.

The history suite streams 43,200 readings to a temporary file and checks an export concurrent with a database clear. A simulated read failure must preserve an existing destination. The registry suite also checks that a same-name replacement survives deletion of the original object.

A separate opt-in test checks the ID and metadata of the active conversation. Only run it from a Codex session where reading that metadata is intended.

```sh
cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features --lib local_session_probe -- --ignored
cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features --lib context_cost_probe -- --ignored --nocapture
```

The second command compares cached discovery to two fresh snapshots around it. It counts the same PID and creation time between those snapshots and separates transient entries. All machine-specific tests are opt-in. Keep their output local.

### Checking responsiveness during import

```sh
cargo run --manifest-path src-tauri/Cargo.toml --no-default-features --example latency
```

This creates 1,200 disposable files outside a synthetic session workspace, imports their receipts on the background worker and concurrently issues the release-all request from the controller. The JSON result includes total import time, overlap, release-request time and snapshot latency. This measures backend calls. Input delay and restoration of a real job are separate tests.

### Build parallelism

Run `python scripts/compare_parallelism.py` with Python, psutil and Cargo on PATH. The script builds four temporary local packages offline, warms the compiler, alternates four and two Cargo jobs twice, and checks completion files on every trial. Each build script keeps 56 MiB of test data and validates it before returning. The observer samples the marked workers. Compiler, cache and host usage are outside that measurement.

### Checking actual controller cost

The optional measurement script needs Python 3.10+ and psutil. Run it separately from DeskYield using the PID of the desktop process, replacing 1234 with the actual PID.

```sh
python scripts/measure_windows.py 1234 --seconds 65 --out local.measurement.json
```

Measure the visible window, then close it to the tray and repeat after the renderer exits. The script groups DeskYield and its own WebView2 descendants. Private bytes measure committed private memory. A sum of process working sets can double-count shared pages. CPU is normalized over all logical processors. I/O counters include pipes and other device operations, so write I/O is not equivalent to bytes written to the SSD. The optional database folder counter is file growth, not device traffic.

When measuring a normal minimize, keep an unsaved rule visible first and verify the draft and the persisted rule independently on restore. On supported Windows builds the controller requests a [lower WebView2 memory target](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_19). This is a hint. Closing to the tray releases the renderer itself.

Do not compare results taken during UI interaction to an idle run. Keep the host load comparable. Capture has a separate helper, whose own counters are reported back to the settings page when available. A collector can require greater permissions than a separate measurement script has. Do not elevate the desktop application to work around that.

### Manual creation-event check

1. Use an empty, disposable project and start capture from the desktop. The OS prompts only for the read-only collector.
2. Have a supported agent create one file and install an offline test package outside its workspace. In the same directory, create a different file from an unrelated program. Have the agent modify a file that already existed.
3. Verify the creation chain, session workspace and actual destination. Do not count ordinary neighboring files or a pre-existing overwrite as new.
4. For a registry fixture, compare a new user software key with a second open of an existing key. Disposition 1 qualifies. Disposition 2 does not. A missing hive leaves the relative name read-only.
5. Stop capture and confirm that the typed receipts stay readable. Do not perform destructive tests on installed applications or the user's original data.

### Known limitations

Recorded creation is not proof of exclusive ownership. An elevated installer service, a process that exits before its context is observed, an unsupported agent or a filesystem without birth time may prevent attribution. On Windows, native Job Objects can reject an assignment under an incompatible parent job. Priority slots keep eligible workers runnable. They cannot change a client’s network timeout or revoke memory it has allocated. A registered uninstaller is never executed from an untrusted registry string.
