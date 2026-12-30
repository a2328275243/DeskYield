# Contributing

Use the release prerequisites in the README. Keep changes to process discovery, authority and cleanup separate. A new heuristic for a monitor must never silently expand cleanup permissions.

- Add a positive and a negative case to any new artifact parser. Include PID reuse, shared directories or unrelated concurrent activity where relevant.
- Validate CPU and memory behavior using disposable child processes. Keep live client detection probes opt-in and read-only. Use isolated test settings for configuration writes.
- Include Chinese and English strings for interactive controls. Test a narrow window and keyboard navigation.
- Avoid submitting raw transcripts, activity logs or paths. Synthetic fixtures with explicit provenance belong in tests.
- Run the suites listed in [the verification guide](docs/verification.md), keep lockfiles in sync and describe platform limitations in the change.

Changes to the parser or telemetry schema should also describe the retention and recovery implications for existing installations.
