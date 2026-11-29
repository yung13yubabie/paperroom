# Paperroom startup and idle memory diagnosis
Use PowerShell 7 and Python 3 (standard sqlite3 module) in a Windows user desktop. Run the same script with the exact reported EXE and with the new candidate, separately, on the same host. Close other Paperroom instances, don't interact with the sampled windows, and use the same Windows session, DPI, window state, power mode, and background workload for both. If reproducible only on the original user's workspace, first reproduce on a user-made copy; this script intentionally uses only synthetic notes. Don't run against the live user workspace.

```powershell
pwsh -NoProfile -File ./scripts/windows-idle-memory.ps1 -Exe ./Paperroom.exe -OutputDirectory ./idle-candidate
```

The EXE is copied into isolated new portable folders. The checks sample from startup, allow 30 seconds after the editor becomes available, then hold for five minutes, for both a fresh workspace and a copy of a workspace containing 24 saved native notes. The copy is taken only after verified normal shutdown and absence of SQLite's WAL/SHM files. Measurements don't connect to SQLite or issue checkpoints. Record the original Windows build, test clock and exact EXE digest alongside results. Report rows for the warm-up, first settled, midpoint, and final samples. Run a second time if results differ, and use a larger `-IdleSeconds` if the reported rise is slow.

* Rising working set with flat or plateauing private bytes, GDI, USER and handles is not a confirmed leak; resident pages can move in and out.
* Sustained post-settle private-byte growth on repeat runs warrants allocation/ownership tracing. Increasing GDI/USER or kernel handles suggests a separate lifetime issue even when memory looks flat.
* CPU and WAL activity help distinguish periodic background work, but don't prove what retained memory. Correlate changes by time, don't compare only endpoints or call passing this diagnostic proof that a leak is impossible.
* CI: after the Windows x64 smoke-test binary is built in `.github/workflows/windows.yml`, the following can run as a dispatch-only step if normal CI's runtime budget is too tight. Report "not run" if no interactive Windows runner was available rather than treating a Linux parse as a pass.

```yaml
- name: Sample actual Paperroom startup and idle resources
  shell: pwsh
  run: |
    ./scripts/windows-idle-memory.ps1 -Exe ./target/x86_64-pc-windows-msvc/release/paperroom.exe -OutputDirectory (Join-Path $env:RUNNER_TEMP 'paperroom-idle')
```

If uploading evidence, attach only the two CSV files and `summary.json`; do not upload executables, workspace directories, or fixture databases with the logs.
