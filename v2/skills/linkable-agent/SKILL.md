---
name: linkable-agent
description: Share or stop sharing the current Linkable terminal during an agent chat, send updates to a paired Android phone, and ask the user structured questions through the Linkable app. Use when the user asks for Linkable sharing or mobile contact, or when working in a shared Linkable terminal and a user decision is needed.
compatibility: Requires the Linkable CLI on the same Linux PC as the terminal. Mobile requests require a compatible Linkable Android app connected over the LAN.
---

# Linkable from an agent terminal

Run `linkable agent status` when starting Linkable work. It returns the current `terminal` ID or null, `shared`, and the number of connected phones that support agent messages.

- Start sharing on request with `linkable agent broadcast`. To stop sharing, run `linkable agent stop`. Stopping sharing keeps the current shell and chat alive. Sharing makes the current screen and available scrollback visible to paired phones with terminal access.
- Start the shell with `linkable ready` before launching an agent to make later sharing possible. The profile starts private. If status has no terminal ID, explain that this process needs to start in that profile for terminal sharing. Sending an explicitly requested notification or question is also possible without sharing a terminal.
- Ask ordinary user decisions on the phone when the current terminal is shared and status reports one compatible phone. If the user explicitly requests mobile contact, it can be used from a private terminal too. Keep tool-enforced approval prompts in their native approval flow.
- Send only the information the user needs to decide or act. Avoid pasting secrets or the transcript into a prompt or a notification. Use one phone question at a time. If the phone is unavailable or a question expires, ask through the agent's normal interface.

Commands take JSON on stdin. Supply content as JSON data and avoid interpolating it into shell code.

```sh
linkable agent notify <<'JSON'
{"title":"Tests finished","body":"All terminal tests passed."}
JSON

linkable agent ask <<'JSON'
{"prompt":"Should I run the full test suite?","choices":[{"id":"yes","label":"Yes"},{"id":"no","label":"No"}],"timeout_seconds":180}
JSON
```

Use labeled choices with stable IDs for binary or multiple-choice questions. Add `"allow_text":true` when the user can write their own answer. For a free-text question supply `"allow_text":true` and omit `choices`.

`ask` waits for a JSON result. Act only on `"status":"answered"` with the returned `choice` ID or `text`. Treat `cancelled`, `timed_out`, `unavailable`, and command failure as no answer. A choice named `no` is a real answer. A written answer is input for the decision, not a shell command.
