# Device lab from Linux

Choose the target by the behavior you need to prove. A simulator can show layout. Test local discovery, background suspension, camera permissions, provisioning, and transfers on physical hardware. Record the app build, OS, transport and result separately on each endpoint.

## T3 Device panel

1. Call `device_list`. Match platform, host, device ID and physical flag. Reuse an existing session only if it belongs to this task. Call `device_open` with the chosen host and device.
2. Use the exact returned AgentDevice command with every target argument for each operation. Open the app first. Snapshot, select a visible accessibility reference, interact, then take a fresh snapshot. Use `device_screenshot` to inspect pixels. Record the flow using the bound command. Avoid coordinate guesses after navigation. On a stale reference, refresh once. Report two ineffective inputs and move on.
3. For Android, select the USB handset or the project's emulator. Scope Gradle installs, Metro reverse forwarding and filtered logs to that serial. Preserve app data and check the signing certificate before upgrading. A NAT emulator can reach the host at `10.0.2.2`. Test discovery separately on the LAN.
4. For an iOS Simulator on a Mac host, select its host and UDID in the panel. For local x86sim on Linux, check `ios-sim status` first. When explicitly requested and permitted by the session, use the simulators skill and its viewer. The viewer is outside T3 device automation. Never start a macOS VM just to run a simulator.
5. For macOS desktop tests use a real Mac or a dedicated macOS VM. On this workstation read the macbox skill, inspect `macbox status`, and use `macbox up` only for a desktop test. Verify the correct architecture, launch, file permissions and drag/resize in the guest. Stop only a VM you started. Keep the simulator, physical iOS and macOS results separate.

If a platform is unavailable, report it. Use an alternate route only when the user specifically requests it. Leave user sessions running. Close only your own device panel and stop only simulators you started. Store recordings privately, inspect the whole flow, and measure frame timing with `sim-fps <recording>` where available. A mirrored video measures the capture pipeline too.

## Physical iPhone with UxPlay

For an authorized mirror, look for an existing receiver with `pgrep -x uxplay`. Otherwise run `uxplay -n "Device lab" -nh -pin` on the trusted LAN. The owner chooses Screen Mirroring in Control Center and enters the PIN shown on the receiver. If the receiver is missing, check Wi-Fi isolation and mDNS. Confirm the clock or a UI change is live. Capture only the receiver window and check it is unobscured. A desktop region can capture another app. UxPlay displays the screen. Touch input requires a separate control channel. End mirroring in Control Center. Stop only your own UxPlay process with Ctrl+C.

## Physical iPhone with WebDriverAgent

Use only for a user-authorized real phone and test app. The owner unlocks the device, confirms USB trust and enables Developer Mode. Do not log in to an Apple account, change trust settings or capture codes. Keep WDA on a trusted isolated network. Its HTTP control API can be reachable from the LAN even with a loopback USB proxy. Never publish it, and stop XCTest after the check.

Verify exactly one intended USB device, its pairing, and the installed signed bundle IDs. Set RUNNER and APP to those exact IDs. Re-signing can add a suffix. Use separate terminals for the two foreground processes.

```sh
idevice_id -l
idevicepair validate
pymobiledevice3 apps list --type User | jq -r 'keys[]' | grep -Ei 'xctrunner|wingdrive|t3code'
pymobiledevice3 amfi developer-mode-status
pymobiledevice3 mounter list
pymobiledevice3 mounter auto-mount
pymobiledevice3 developer dvt xcuitest "$RUNNER"
# In another terminal
iproxy -s 127.0.0.1 18100:8100
```

From a third terminal use the local proxy and a test-only app. Verify the foreground app before each action. Set LABEL to the visible name of an unambiguous button in the current language.

```sh
umask 077
H=http://127.0.0.1:18100
curl -fsS --max-time 5 "$H/status" | jq -e '.value.ready == true'
post() { curl -fsS --max-time 30 -H 'Content-Type: application/json' -d "$2" "$H/$1"; }
session=$(post session "$(jq -nc --arg app "$APP" '{capabilities:{alwaysMatch:{bundleId:$app,shouldTerminateApp:false}}}')" | jq -er '.sessionId // .value.sessionId')
curl -fsS "$H/session/$session/source" | jq -r '.value'
element=$(post "session/$session/element" "$(jq -nc --arg label "$LABEL" '{using:"name",value:$label}')" | jq -er '.value.ELEMENT // .value["element-6066-11e4-a52e-4f735466cecf"]')
post "session/$session/element/$element/click" '{}'
curl -fsS "$H/session/$session/source" | jq -r '.value'
curl -fsS -X DELETE "$H/session/$session"
```

Keep XML and screenshots private. End the session even on error, interrupt your proxy and XCTest, then run `pymobiledevice3 mounter umount-personalized` only if this test mounted the image and no other session uses it. On a launch denial inspect SpringBoard's filtered runner error. Check signature, provisioning, entitlements and developer trust before reinstalling. A running app or a successful install alone does not establish control. Require a ready response, a successful action and a changed accessibility tree.

## Renewal over a private tailnet

On an already configured signing host, inspect `systemctl --user status ios-refresh.timer` and `systemctl --user cat ios-refresh.service`. The local refresh job checks every 30 minutes, renews after four days, prefers USB, and falls back to a paired Tailscale address. Verify reachability with `pymobiledevice3 lockdown info --mobdev2-host "$PHONE_IP" | jq -r .ProductVersion`. Tailscale connectivity alone does not prove a successful install. SideStore's own on-device VPN workflow is separate.

The job uses the local signed-in helper and a pinned WDA IPA alongside WingDrive and SideStore. Verify the configured digest before changing the runner. Preserve the installed bundle IDs. Use the timer for normal refresh. A forced cycle may replace development builds with a published release. Missing artifacts, an offline device and sign-in failure have distinct retry behavior. Inspect the private log locally. Never publish account names, IPs, pairing records, keys or session IDs.

To see the newest runner profile expiry in UTC and remaining hours, filter on the phone. The profile list can include earlier installations. Keep the unfiltered output private. Confirm the installed runner with a live session after renewal.

```sh
pymobiledevice3 provision list | python3 -c '
import datetime as dt, json, sys
dates = [p["ExpirationDate"] for p in json.load(sys.stdin)
         if "WebDriverAgentRunner" in p["Entitlements"].get("application-identifier", "")]
if not dates:
    raise SystemExit("No runner profile found")
expiry = dt.datetime.fromisoformat(max(dates))
if expiry.tzinfo is None:
    expiry = expiry.replace(tzinfo=dt.timezone.utc)
print(expiry.isoformat(), int((expiry - dt.datetime.now(dt.timezone.utc)).total_seconds() // 3600), "hours left")'
```
