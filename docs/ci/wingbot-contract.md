# Wingbot companion contract

WingDrive uses the name Wingbot for three integrations. The desktop
talks to an agent over HTTP and server-sent events. The
[registry app](https://github.com/apps/wingdrive-wingbot) reviews adapter
pull requests. The [Discord workflow](../../.github/workflows/discord.yml)
posts notifications through webhooks. Neither notification path provides
the desktop API. Keep their credentials out of the desktop build.

The desktop client originated in the separate
[companion project](https://github.com/spacedriveapp/spacebot/tree/v0.5.0/packages/api-client).
Commit c74f31037 renamed the alias and sibling path. You can verify the
contract without creating a service or publishing a fork.

## Repeat the Linux x86-64 check

Use Bun, Python 3 and a trusted checkout of the upstream v0.5.0 tag.
Download the x86_64 GNU Linux archive from the
[release](https://github.com/spacedriveapp/spacebot/releases/tag/v0.5.0).
The tested archive has SHA-256
`fbfbc2f06bbaa2c64e1aa659aed0fd174e25deae0b467540527326e958232216`.
Verify the archive before extracting it. From the WingDrive root run

```sh
python3 scripts/tests/wingbot_live.py /path/to/checkout /path/to/extracted/spacebot
```

The runner starts the binary on a temporary loopback port with a fresh
home, data directory and main agent. An unused local provider address
activates the agent without a key or inference request. Without that
setting the health endpoint succeeds in setup mode while the conversations
endpoint returns 404. The runner waits for the agent, seeds one conversation
and one task, then runs the read-only Bun probe and removes the instance.
Empty lists, repeated IDs and incompatible fields fail the check.

On 2026-12-21 both tests passed with Bun 1.4.5 against the v0.5.0
release and its matching client, then against source revision 5c2ee47b
and its client. The source build used OpenSSL 3 and emitted a future Rust
compatibility warning for proc-macro-error2 2.0.1.
This verifies the two list operations. It does not certify model output,
task edits, voice or remote hosting. The upstream client lacks the task
update and delete methods expected by the desktop. Keep the fallback in
normal builds until a compatible client is supplied. The test checkout
never changes the desktop alias.
