# Desktop lines without hits

The [coverage replay](coverage-inventory.md) on Ubuntu 24.04 measured
6,771 of 7,601 desktop production lines at `8e837a8369c4cd4e228dffa6695596908c49a369`.
These 830 lines are the zero-hit DA records for apps/tauri/ in the
filtered merged.lcov. Ranges include both endpoints. Use this revision
when looking up line numbers. The new tests need a fresh full run to
measure their effect. Core file undo tests count toward core.

| Path under apps/tauri/ | Missed | Lines |
|---|---:|---|
| `src-tauri/src/main.rs` | 250 | 210, 352, 402, 408-410, 438, 442-444, 512, 605, 662, 678-679, 693, 729, 731-732, 740, 789, 794, 802, 836, 845, 852, 869, 882, 888, 911, 916, 925, 949, 979, 981-982, 1004-1005, 1053-1055, 1059-1060, 1100, 1120-1121, 1130, 1132, 1136-1137, 1157, 1165-1166, 1206, 1208, 1210, 1231, 1272, 1295, 1307, 1315-1319, 1321, 1339-1340, 1409-1410, 1420-1426, 1525-1527, 1529-1536, 1617, 1710, 1718, 1769, 1837, 1938, 2040-2047, 2073, 2083, 2085, 2117, 2119, 2437, 2443, 2449-2450, 2453-2457, 2459, 2461-2463, 2465, 2467-2475, 2483, 2493, 2500, 2508, 2528, 2560, 2565, 2582, 2585, 2691, 2693, 2695, 2697-2698, 2700-2702, 2704-2709, 2711, 2713, 2715-2716, 2718, 2721-2722, 2724, 2726-2729, 2733-2734, 2736, 2740, 2749-2755, 2758-2769, 2771-2775, 2777, 2779-2781, 2784-2785, 2793, 2795-2797, 2800, 2805, 2881-2887, 2891-2893, 2895-2896, 2898-2900, 2903-2907, 2909-2911, 2915-2920, 2922-2928, 2955, 2975, 3150, 3234, 3237-3239, 3245, 3274 |
| `src-tauri/src/nearby.rs` | 146 | 24, 36, 41-50, 53-56, 60-73, 75-78, 80-87, 89, 91-95, 97-112, 114-116, 118-122, 124-130, 132-144, 146, 148-154, 156-163, 166-173, 175-179, 181-190, 192-194, 196, 198-202, 204, 209-213 |
| `src-tauri/src/appearance.rs` | 58 | 34, 36, 69-75, 77-82, 146, 159, 180, 192, 219-231, 233-234, 236, 238-245, 247-249, 251-254, 256-263 |
| `src-tauri/src/windows.rs` | 46 | 185-188, 302, 338, 344, 541-542, 544-553, 571, 613, 615-618, 641, 711, 718, 723, 738, 742, 775, 781, 796-797, 813, 898-906, 908 |
| `src-tauri/src/file_drag.rs` | 32 | 20, 24, 108, 110, 124-131, 145-149, 166-167, 169, 176-180, 184-185, 188, 194-197 |
| `src/stubs/wingbot-api-client.ts` | 32 | 167-169, 176-178, 182, 184-192, 199-204, 206-212, 225-226, 229 |
| `src-tauri/src/server.rs` | 25 | 53, 145, 147, 149, 164-166, 197-200, 239, 249, 277, 300-302, 357, 359, 392, 460, 492, 520, 532, 646 |
| `src-tauri/src/terminal.rs` | 24 | 98, 161, 165, 193, 197, 219, 236, 238, 246, 264, 302, 325-326, 364, 434, 478-480, 510-514, 518 |
| `src-tauri/src/background.rs` | 22 | 169-183, 201, 232, 263, 323, 350-352 |
| `src-tauri/src/notifications.rs` | 18 | 86, 337, 451, 489, 498, 570, 573, 577, 609-614, 623, 641, 731, 739 |
| `src-tauri/src/file_chooser.rs` | 16 | 163, 192, 210-211, 230, 254, 290-295, 302, 369, 402, 422 |
| `crates/file-opening-linux/src/mime_apps.rs` | 15 | 98, 105, 128, 163, 171, 177, 187, 235, 249, 252, 280-283, 358 |
| `src-tauri/src/gvfs.rs` | 12 | 51-55, 123, 199, 222, 240, 296, 320-321 |
| `src-tauri/src/files.rs` | 11 | 15, 53-55, 91, 175, 191, 193, 250, 289, 304 |
| `src-tauri/src/keybinds.rs` | 11 | 47, 62, 86-94 |
| `src-tauri/src/scheduled_task.rs` | 11 | 57-62, 64-67, 69 |
| `crates/file-opening-linux/src/lib.rs` | 9 | 44, 101, 114, 128-132, 143 |
| `src-tauri/src/drag/mod.rs` | 9 | 83-84, 90-91, 153-155, 181-182 |
| `src-tauri/src/file_opening.rs` | 8 | 47, 61, 72, 84, 96, 133, 143, 151 |
| `crates/file-opening-linux/src/service_menus.rs` | 7 | 123, 130, 149, 177, 200, 203, 254 |
| `src-tauri/src/clipboard.rs` | 7 | 77, 100, 103, 120, 156, 159-160 |
| `src-tauri/src/updates.rs` | 7 | 73, 81, 97, 113, 134, 142, 227 |
| `crates/file-opening-linux/src/desktop_entry.rs` | 6 | 67-70, 91, 176 |
| `src-tauri/src/drag/commands.rs` | 6 | 6, 119, 127-128, 152, 160 |
| `src-tauri/src/file_chooser/portals_conf.rs` | 6 | 62, 87, 164, 337, 362, 383 |
| `src-tauri/src/network_discovery.rs` | 6 | 59, 61-62, 84, 224, 261 |
| `src-tauri/src/file_chooser/options.rs` | 5 | 67, 187, 190, 409, 430 |
| `src-tauri/src/launch.rs` | 5 | 118, 175, 211, 223, 281 |
| `src-tauri/src/admin.rs` | 4 | 140, 163-164, 181 |
| `src-tauri/src/file_chooser/portal.rs` | 4 | 47, 109, 115, 213 |
| `crates/file-opening-linux/src/host_env.rs` | 3 | 47-49 |
| `crates/file-opening-linux/src/icon_theme.rs` | 3 | 100, 154, 232 |
| `crates/file-opening/src/lib.rs` | 3 | 64-66 |
| `src-tauri/src/filemanager1.rs` | 3 | 123-124, 130 |
