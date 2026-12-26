---
name: zragy-logout
description: Sign out of a Gemini Web account on Desktop and resync model commands.
---

# /zragy-logout

Sign out of a Gemini Web account on Antigravity Desktop (handled directly by `zragy-hook` at 0 Antigravity tokens):

- `/zragy-logout`: sign out the active account, remove its isolated profile, auto-switch to any remaining backup account, and resync dynamic model skills.
- `/zragy-logout <email>`: sign out a specific connected account.
- `/zragy-logout all`: sign out all connected accounts and clear dynamic model skills.

## Do not use this skill when
- Running on Android ZR (manage accounts from Settings > Application ZR > ZRagy) or only pausing relay (use `/zragy-off`).
