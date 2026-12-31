# Verification guide

[Platform and client scope](compatibility.md) · [Creation and recovery rules](attribution.md)

Run checks in a disposable workspace. Use the Node.js and Rust versions listed in the project README. Keep all machine-specific reports, captures and logs outside Git.

```sh
npm ci
npm run check
npm run build
npm test
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets --all-features -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml --no-default-features -- --test-threads=1
cargo build --locked --manifest-path src-tauri/Cargo.toml --no-default-features --example bridge
npm run test:e2e
```

The UI suite uses local Chrome on Windows or Playwright Chromium. Run `npx playwright install chromium` if needed. The test bridge uses standard I/O and a private in-memory controller. It rejects capture, external control and client configuration writes. The update result in this suite is a fixture.

## Optional checks

- The native suite starts its own disposable child processes. Run it serially. Some ignored tests are child entry points, so never run all ignored tests at once.
- Use `--mixed-seconds 3600` with the `endurance` example to exercise foreground and background sampling transitions, incremental history reads and a database reopen. It does not open a desktop window or change external processes.
- Run the `latency` example under `--no-default-features` to exercise a receipt import while servicing controller requests. The `endurance` example uses a temporary database. Give it `--wall-seconds 3600` for one hour of monitor-only operation or `--replay-hours 48` to test retention with simulated readings. A replay cannot measure actual uptime.
- The optional Windows `clients` integration test requires an isolated directory matching the layout in `src-tauri/tests/clients.rs`. Set `DY_PROBE_PACKAGES` to the absolute directory and run only the `installed_client_entries` test with `--ignored`. Use trusted packages. This invokes version queries in temporary profiles. It cannot establish end-to-end agent behavior.
- To verify a synthetic Kimi Code v2 session, set `KIMI_CODE_HOME` to the isolated catalog, `DY_TEST_KIMI_SESSION` to its synthetic session ID and `DY_TEST_PROJECT` to the expected project root. Run the single `installed_kimi_index` ignored test. Do not submit the catalog.
- On Windows, `python scripts/measure_windows.py <desktop-pid> --seconds 60` uses psutil to sample the controller, renderer and recovery helper. Supply `--collector-pid` separately for an accessible event collector. Compare direct tray startup, a visible view and a minimized view at comparable host load.
- Measure CPU and residency on a disposable workload. Check the working set, private bytes, process identity and a progress signal separately. Confirm the original limits are restored after a normal release, a quiet period or abrupt controller exit. An idle worker must remain alive.
- For a live Windows check, start the application as a standard user. Enable the collector only with permission. Compare an agent-created file and key to an unrelated creation and an overwrite in the same directory. Move the verified file on the same volume, check the new location and verify that an old selection is rejected. Stop capture, confirm pending records were drained and remove only your own fixtures.
- Compare game CSVs from one process and swap chain per file. Use the same game, scene, duration and settings. One-percent low uses the reciprocal of the mean duration of the slowest one percent of frames, rounded up to a whole sample. Do not infer gameplay or hardware input latency from the WebView benchmark.

## Packages

After the Windows bundle and portable packaging steps, verify the SHA-256 digests, ZIP allowlist and executable version. Test installation and uninstallation in a fresh user profile. Confirm that a normal uninstall leaves application data and any held items intact. Avoid testing an upgrade against someone's live profile.
