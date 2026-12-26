---
name: zragy-setup
description: Run one-time ZRagy Desktop setup to install binaries and hook configs.
---

# /zragy-setup

Run one-time setup for the installed ZRagy plugin on **Antigravity Desktop**:

- **Windows:** Execute `scripts\zragy-setup.cmd` inside the ZRagy plugin directory. It downloads `zragy-windows-x86_64.zip` into `%USERPROFILE%\.config\zragy\bin\` and updates `hooks.json` and `mcp_config.json`.
- **macOS / Linux:** Execute `sh ./scripts/zragy-run.sh --bootstrap` inside the ZRagy plugin directory.
- After setup finishes, tell the user to restart Antigravity Desktop once, then run `/zragy-status` or `/zragy-login`.

## Do not use this skill when
- Running on Android ZR (ARM64 binaries are already precompiled in the marketplace package).
