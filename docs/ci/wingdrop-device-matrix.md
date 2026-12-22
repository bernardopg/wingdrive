# WingDrop device checks

Run these checks on a candidate build before reporting a fix on physical devices. Keep an installed-release baseline in a different directory. Record the commit or artifact digest on every device. A version label alone cannot distinguish two builds of the same release.

## Four endpoints, twelve directions

Use the ThinkPad, homelab server, physical Android phone and physical iPhone. For each sender, send a different file to each of the other three receivers. Use an empty directory outside the checkout for each run.

```sh
run=$(mktemp -d)/matrix
python3 scripts/tests/wingdrop_matrix.py prepare "$run"
```

1. Confirm both sides list the same peer identities. A connected transport does not establish that the receiver knows the sender. If only one side shows the pairing, get permission to pair again. Protect the invitation and the pairing words.
2. Stage only the contents of `send/<sender>/` on that sender. Each file contains 1,048,593 bytes specific to the run and route. Keep the original file name. Use the system document picker or an authorized file provider for mobile input.
3. Keep automatic acceptance off for the first run. Start an offer, check that the sender shows the wait, check the receiver's sender name, size and file name, then accept. On a server use `wing network wingdrop pending` and `wing network wingdrop accept <drop-id>`. Never accept an unrelated offer.
4. Record the sender job and receiver offer state separately. Match the saved name with the final receiver path. Copy the actual received file to `received/<receiver>/`. For a private mobile sandbox, export the saved file or return it from that phone to a clean verification directory. Record the extra hop. If the data cannot be read, leave the route unverified.
5. Verify the twelve receipts. The verifier reconstructs the expected bytes from the run identifier. It checks file size and SHA-256 and exits with status 1 if any route is missing or corrupt. Keep the report private. It validates content, so also retain evidence of the actual route and completion on both sides.

```sh
python3 scripts/tests/wingdrop_matrix.py verify "$run"
```

## Failure and consent checks

- Decline one transfer, cancel a second, and let an unanswered offer expire. Check both ends and confirm no partial output remains. Repeat after a reconnect. Check a second file with the same name leaves the original intact.
- Switch away and reopen the app during an offer. Check for exactly one actionable prompt while it is valid. Keep the network tab visible through several refreshes. The device list must stay mounted. Pull to refresh and verify error recovery.
- With permission, trust one sender on a single receiver. Repeat a small transfer without a prompt. A different sender must still prompt. Revoke and repeat. Verify a disabled receiver rejects all offers. Restore the initial policy. Do not use the global acceptance switch as a substitute for a peer grant.
- Verify keyboard and pointer resizing on both sides of Tauri and web. Reduce the window width, expand the terminal, then reopen. Check reachability of overflow actions and device settings. Inspect screenshots, record the flow and keep frame timing separate from network latency.

Delete only the identified test files and cancel only your own outstanding jobs. Keep the completed, failed and untested cases distinct.
