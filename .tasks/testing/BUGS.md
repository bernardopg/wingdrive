# Bugs encontrados na ampliação de cobertura

## The volume monitor never ran in the app, 2026-12-23

`Services::init_volume_monitor` had no caller, so `volume_monitor` stayed `None`
and `start_all_with_config` skipped it. A tracked volume kept the `last_seen_at`
and free space of the day it was added, an unplugged drive stayed online, and
the setting for tracking external drives did nothing. Peers resume volume sync
from `last_seen_at`, so once it was 25 days old every catch-up, about one per
minute, became a full sync. The tests passed because they built the service by
hand; a check in a running wing-server showed that no row changed. The core now
starts the monitor, and `a_running_core_renews_the_state_of_a_mounted_volume`
in `core/tests/volume_offline_test.rs` covers it through `Core::new`.

## WingDrop showed the previous inbox contents on Android, 2026-12-22

On the physical Moto G7, receive a file, select Show, return to Network and
receive another file from a second paired device. Both transfers completed
but Show still listed only the first file. Reopening the app exposed the second
file and both exports matched their original SHA-256 digests. Publishing a
file left the ephemeral scan marked complete and the mobile query still
held the old listing. Invalidate the scan on publication and refresh the
Explorer query when the incoming list gains a completed transfer, including
when the app missed the event while suspended.

## Android camera module missing at startup, 2026-12-21

The first local MOB-018 release build exited on Android 16 AOSP at startup
with `Cannot find native module 'ExpoCamera'`. Gradle excluded Expo Camera
but Metro resolved PairingCamera.ts before PairingCamera.android.tsx.
Using the same .tsx extension for both makes Metro select the Android view.
The APK check inspects the packaged Hermes bundle to catch this mismatch.

## Mobile startup overwrote a renamed device, 2026-12-21

On Android 14 x86_64, rename the device in Settings, install a higher version
with the same key and open the app. The model replaced the chosen name even
though the library and its indexed file survived. Mobile startup passed the
model to DeviceManager on every launch. The bridge now supplies the model
only for a new configuration. See mobile_model_only_seeds_the_first_launch
and the repeated installation in MOB-009.

## A delayed update overwrites an acknowledged edit, 2026-12-21

On a35a364, Linux Rust (verify) returned Bob instead of Alice in
offline_updates_to_the_same_tag_converge_on_the_later_hlc. Replaying the
losing edit after both peers acknowledged and pruned the winner reproduced
the failure locally. Pruning removed the only clock used for conflict checks.

## A disconnected Linux mount hides healthy volumes, 2026-12-21

The isolated 3.16.1 server reported a volume manager initialization error.
With a disconnected FUSE mount, LC_ALL=C df -h -T lists valid filesystems
but returns 1. On 0ad1bf633, detect_volumes in core/src/volume/platform/linux.rs
discarded stdout on any nonzero status. The detector now accepts exit 1
only when at least one row survives parsing and filtering. The regression
test covers a disconnected mount, a signal, filtered rows and empty output.
No external mount was changed.

## Sidebar folders were unreachable by keyboard, 2026-12-21

On 0ad1bf633, Chromium with the web client and an isolated Linux server
reported zero tab stops inside FolderTree. The tree items were plain divs,
and the disclosure buttons had tabIndex -1. Focusing Computer and pressing
ArrowLeft left the root expanded. Keyboard users could not navigate folders.
The first root now accepts Tab and tree items handle keyboard traversal and
activation. FolderTree.test.tsx and scripts/release/explorer.cjs reproduce
the interaction with React and the browser respectively.

## A rounded percentage masked a coverage regression, 2026-12-21

On 8e837a836, check_component_floors in scripts/coverage-ratchet.py
accepted 9,119 of 10,000 lines against 91.2% because it compared the
rounded display value. The gate and report now compare the raw ratio.
test_rounded_percentage_cannot_hide_a_regression rejects 91.19%.
A separate stale-summary test rejects a different measured commit.

## Concurrent app settings writes, 2026-12-21

- SETS-000. Five concurrent config.app.update actions reproduced a JSON parse failure with trailing characters. Serialize the read, modify and save sequence per core and atomically replace the file. The regression reopens the saved configuration after shutdown and verifies all five patches.

## Copy action completion on Linux, 2026-12-20

- In the Linux integration suite on 630251950, the dangling link existed before the nested file. The symlink test read `inner/file.txt` too early and failed with `NotFound`. Wait for the dispatched copy job before checking the entire tree.

## Parallel mirror test isolation on Linux, 2026-12-20

- FSYNC-004. With two test threads, opening a second temporary core changed the process-wide device UUID while the first validated its source. Both the GitHub Linux job and a local replay reported a foreign device for a local folder. Hold one async guard across each fixture lifetime.

## Mirror history after restore on Linux, 2026-12-20

- FSYNC-004. Replace a three-byte file in Explorer and restore generation 1. Its history changed from one copy and three bytes to zero. Recovery completed an already finished generation with default statistics. The integration test now compares the recorded counts before and after restore.

## Filename order before pagination on Linux, 2026-12-20

- SRCH-001. In a disposable deep index, request ascending names for `"ledger report" AND NOT old OR invoice`. Both the CLI and background response returned ledger report before invoice. The materializer honored relevance but kept candidate order for other fields. The workspace replay now checks expected names independently before comparing IDs.

## Directory restart on Linux, 2026-12-20

- JOB-003. Copy a folder to a new destination, pause after the first files arrive, restart the daemon and resume. The old daemon treated its own partially written destination as a drop target, creating an extra nested folder. The first files also generated two completion callbacks.
- Run `python3 scripts/tests/copy_lanes.py --recovery` with a disposable profile. Compare the exact destination layout, contents and the inodes of previously published entries. Check cancellation events separately from file progress.

## Desktop audit on Linux, 2026-12-13

- DESK-101. On a disposable NTFS location, stop the daemon, rename a file and delete a second file. After recovery, FTS5 retained both obsolete terms. The old name returned the renamed file. Test with a populated external-content table and verify integrity after an upgrade and subsequent mutations.
- DESK-102. Select Deep and remove a displayed rule in the location inspector. Switching tabs reverted both changes. The history and device list were static samples. The scan state showed 0% for the entire scan and job cards included English messages in Portuguese.
- DESK-103. Open filters at 1400 by 750 with both side panels and shrink to 768 by 500. The search actions and all result rows disappeared.
- DESK-104. A fixed NVMe at /mnt/devcache offered Eject alongside a USB disk because the path alone determined mount type. No internal disk was ejected.

## Repeated content statistics scans competed with search

- On 2026-12-13, startup on a Linux library with 1.1 million files logged a locked database updating content counts. Library::update_content_kind_counts_static reset every count before running a correlated scan for each of 25 kinds. A failed second write could leave the reset visible.
- Compute grouped counts once and update all kinds in one statement. The read-only comparison on the shallow index took 2.596 s versus 0.102 s and returned the same 25 counts. The library manager regression includes duplicate files, a directory and a stale count.

## Location search checked FTS once per entry

- On 2026-12-13, the Linux daemon spent 15.85 s finding 100 ledger matches among 100,000 USB files. SQLite started with the location closure and probed FTS for each descendant in FileSearchQuery::execute_fts5_search.
- On one read snapshot, the original SQL took 11,762 ms and the FTS-first plan took 2.88 ms. Both returned identical ordered IDs and BM25 scores. Keep the indexed closure lookup after the FTS match. See SEARCH-001 for end-to-end tests.

## Concurrent verification reused recovery output

- On 2026-12-12, verification during startup recovery reused the persistent job for the same root. The private in-memory index stayed empty and all 100,101 entries appeared stale. A separate run matched the whole tree.
- Keep jobs with private ephemeral output independent of persistent walks. Test the deduplication key and run verification during a recovery.

## Signal shutdown dropped an active recovery

- On 2026-12-12, SIGINT during a million-file recovery dropped the RPC server future. A worker panicked with `TaskHandle done channel dropped before sending a result`. SQLite rolled back all edits and the next startup marked the run interrupted.
- Let the RPC server shut the core down on process signals, as it does for a remote stop request. Stop the dispatcher after persisting paused jobs. The repeat run exited cleanly and the next manual recovery completed.

## Index verification exceeded SQLite's parameter limit

- On 2026-12-12, `wing index verify` on a shallow NTFS USB location with 100,000 files returned `too many SQL variables`. The verifier passed every descendant ID in one statement.
- Select descendants inside SQLite and load directory paths by subtree. Verify the full location and a nested directory with extensions.

## Offline moves kept stale file metadata

- On 2026-12-12 an NTFS USB remount exposed a size of 7 bytes for a new 6-byte file after inode reuse. The CLI also reported a stale modification time. A rename followed by an edit reproduced the same problem in `offline_recovery_reconciles_deep_changes_and_keeps_cold_files`.
- Apply the discovered metadata in the move transaction and invalidate changed content. Check the renamed file on the first recovery pass.

## Earlier daemon settings broke the CLI after INDEX-009

- The Windows CLI suite on 2026-12-12 reproduced a deserialization failure in `settings_show_hides_the_wingbot_token_and_set_sends_flags` with a settings response missing `recovery_enabled`.
- The response defaults to false for older daemons. The regression keeps the original payload and verifies the new flag independently. New daemons still enable recovery by default in their local configuration.

## Recovery lost a new file below a reused parent

- Reproduced on 2026-12-12 with `offline_recovery_reconciles_deep_changes_and_keeps_cold_files`. After adding a nested file offline, the database contained the file but the location closure did not include it.
- Recovery now seeds the directory ID cache when it reuses a parent. The regression checks the new file through the location closure, the deleted file, the edited file, and the IDs of unchanged entries.

## Remote delete handler panics on every request

- Reproduced on 2026-12-03 in `core/src/service/network/protocol/file_delete.rs`, `FileDeleteProtocolHandler::get_all_allowed_paths`. A handler built with the core context answered a `FileDeleteMessage::Request` for a file inside a library location by panicking with "Cannot block the current thread from within a runtime": it read the library manager with `blocking_read()` and listed libraries and locations with `Handle::current().block_on` while it ran on the Tokio runtime. The request should delete files inside library locations or the configured paths and refuse the rest.
- The path check and the allowed-path list are now async and await the library manager, the library list and the location list. The regression `file_delete_requests_remove_only_files_in_allowed_places` in `core/tests/network_rpc_test.rs` failed before the fix with that panic; the four unit tests of the path check now run as async tests.

## A network fingerprint does not verify against its own identity

- Reproduced on 2026-12-03 in `core/src/service/network/utils/identity.rs`. `NetworkIdentity::network_fingerprint()`, the value devices exchange while pairing, hashes the public key to 32 hex characters (the first 16 bytes), while `NetworkFingerprint::from_identity()` used all 64 hex characters of the hash. `identity.network_fingerprint().verify(&identity)` returned false, so `verify` rejected every fingerprint a device produced for itself. It should accept the fingerprint of the same identity and reject another identity's.
- `from_identity` now returns `identity.network_fingerprint()`, so both build the same value. The regression `a_fingerprint_verifies_against_the_identity_that_made_it` failed before the fix (the two hashes differed in length).

## Persistent indexing from `indexing.index` panics the job

- Reproduced on 2026-12-03 in `core/src/ops/indexing/action.rs`, `IndexingAction::execute`, reached by `wing index start --persistent`. For `IndexPersistence::Persistent` the action built an ephemeral browse config and only switched its persistence, so the job had no location and panicked in `IndexerJob` with "Location ID required for persistent jobs". A persistent request should index into the location that holds the path and refuse a path outside every location.
- The action now finds the deepest location containing each path and builds the job for it, keeping the requested scope and mode; a path outside every location fails validation with "is not inside a location". The regression `indexing_action_queues_one_job_per_path_and_rejects_an_empty_request` in `core/tests/indexing_test.rs` panicked with that message before the fix.

## A synced row with a field of the wrong type crashes the apply

- Found on 2026-12-03 in `core/src/infra/db/entities/{tag,audit_log,user_metadata,user_metadata_tag,entry}.rs`, `Syncable::apply_*`. Each field of an incoming shared change was read with `serde_json::from_value(...).unwrap()`, so a peer that sent, for example, a number where a tag name belongs panicked the sync apply instead of rejecting that change. A malformed change should fail with an error that names the field and write nothing.
- The fields are now read with `sync_field` and the new `sync_field_or` (for fields with a default), which return "Invalid <field>: ..." as a `DbErr`. The regressions `tags_sync_their_variants_and_reject_fields_of_the_wrong_type` and `user_metadata_and_its_tags_sync_and_reject_fields_of_the_wrong_type` in `core/tests/database_migration/shared_models.rs` cover it.

## Breadcrumb ancestors come back in ID order

- Found on 2026-12-03 in `core/src/ops/indexing/hierarchy.rs`, `HierarchyQuery::get_ancestors`. The ancestor IDs were read from the closure table in depth order, but the entries were then loaded with an `IN` query that returns them in ID order, so a parent created after its child (a moved folder, a re-indexed tree) appeared in the wrong place in the path. The ancestors should follow the tree from the root to the immediate parent.
- The loaded entries are now put back in the closure-depth order. The regression `ancestors_follow_the_tree_even_when_a_parent_is_newer_than_its_child` in `core/tests/database_migration/hierarchy.rs` covers it.

## File sidecars never count as ready

- Found on 2026-12-03 in `core/src/domain/file.rs`, `File` and `Sidecar`. The sidecar manager stores statuses and formats in lower case (`ready`, `webp`), while the domain compared them with `"Ready"`, `"Failed"`, `"Pending"` and `"Webp"`. A file's ready sidecars were filtered out, `is_ready()` was always false and every sidecar extension came back as `bin`.
- The checks now use `SidecarStatus::as_str()` and `SidecarFormat::extension()`. The regressions `sidecar_status_helpers_read_the_stored_status` and `sidecar_extensions_follow_the_stored_format` cover it.

## Chassis type 30 is reported as a laptop

- Found on 2026-12-03 in `core/src/domain/device.rs`, `detect_form_factor`. The Linux chassis match listed `"30"` among the laptop codes before the tablet arm, so a tablet was a laptop and the tablet arm was unreachable; code 32 (detachable) fell through to `Other`. SMBIOS 3.x defines 30 as a tablet and 31 and 32 as laptops.
- The mapping moved to `form_factor_from_chassis_type`, with 30 as a tablet and 31 and 32 as laptops. The regression `chassis_codes_map_to_form_factors` covers it.

## Thumbnail and proxy jobs ignore the variants, resolution and regenerate flag they were given

- Found on 2026-12-03 in `core/src/ops/media/thumbnail/processor.rs`, `core/src/ops/media/proxy/processor.rs` and `core/src/ops/media/proxy/action.rs`. The thumbnail processor always made the default variants and skipped existing ones, whatever variants and `regenerate` it was configured with. The proxy processor did not read `resolution` or `regenerate` from its settings, so a proxy request for another resolution, or with `force`, made the default proxy or nothing.
- Thumbnails go through the new `generate_thumbnail_variants` with the configured variants and flag; the proxy processor reads `resolution` (an unknown value is an error) and `regenerate`, and the action passes `force` and the hardware acceleration choice through the settings. The regressions `regenerating_a_thumbnail_makes_only_the_requested_variants`, `the_thumbnail_processor_filters_entries_and_reads_its_settings` and `proxy_requests_use_the_requested_resolution_and_skip_other_files` in `core/tests/thumbnail_generation_test.rs` cover it.

## A failed Gaussian splat leaves its temporary folder behind

- Found on 2026-12-03 in `core/src/ops/media/splat/processor.rs`. When the splat command failed, the processor returned the error without removing its `wing_splat_<uuid>` temporary folder. The folder is now removed on failure too; `gaussian_splats_are_made_once_by_the_sharp_command` checks that it is gone.

## The volume monitor never stops and panics when asked if it runs

- Found on 2026-12-03 in `core/src/service/volume_monitor.rs`, `VolumeMonitorService`. `start` gave the refresh loop a copy of the running flag, so `stop` never ended the loop, and `is_running` called `blocking_read()`, which panics on the Tokio runtime. The service now shares one `AtomicBool` with the loop. The regression `the_volume_monitor_marks_a_vanished_drive_offline_and_stops` in `core/tests/volume_offline_test.rs` covers it.

## Location export drops most of the media metadata

- Reproduced on 2026-12-03 in `core/src/ops/locations/export/action.rs` (`action:locations.export.input` with `include_media_data`). The SQL for an image row carried only size, orientation, colour and blurhash: the capture date, GPS position, camera, lens, exposure, artist, copyright and description were left out. Video rows lost the pixel format, colour details, frame rate, audio track, title, artist, album and dates, and audio rows lost the bit rate, album artist, disc number, composer, publisher and copyright. A location imported from that file came back without them. The export should carry every column of the three media tables.
- The three `INSERT` statements now list every column of `image_media_data`, `video_media_data` and `audio_media_data`. The regression `locations_are_suggested_indexed_on_demand_and_exported_with_media` (`library_ops_rpc_test`) replays each exported line in an empty copy of the table; before the fix the image copy had no camera make, GPS position or capture date.

## Tag pattern discovery suggests each tag pair twice

- Reproduced on 2026-12-03 in `core/src/ops/tags/manager.rs`, `TagManager::discover_organizational_patterns`. Co-occurrence is recorded in both directions (A with B and B with A), and discovery turned each direction into its own `FrequentCoOccurrence` suggestion, so two tags used together ten times produced two identical suggestions. Each pair should be suggested once.
- Discovery now skips a pair it has already seen in the other order. The regression `ambiguous_names_rank_by_namespace_usage_and_hierarchy` (`tag_manager_contract_test`) failed before the fix with two patterns for one pair.

## Search ignores the locations filter

- Reproduced on 2026-12-03 in `core/src/ops/search/query.rs`, `structured_filters` (`query:search.files`). `filters.locations` is part of the public search input, but `FilterBuilder::locations` was an empty TODO and `structured_filters` did not call it, so a search limited to one location returned files from every location, and a filter naming a location that does not exist returned everything. Only the files inside the listed locations should match.
- `FilterBuilder::locations` now keeps entries below the root of any listed location (through `entry_closure`), and both the full-text and the empty-query paths apply it. The regression `test_redundancy_and_date_filters_narrow_persistent_results` (`search_test`) failed before the fix: a filter on one of two locations returned the files of both.

## Searching a folder picks the wrong location when folder names share a prefix

- Reproduced on 2026-12-03 in `core/src/ops/search/query.rs`, `check_location_index_mode` (`query:search.files` with a `Path` scope). The location that contains the searched folder was found by string prefix and the first match won, so with a not-indexed location at `.../docs` and an indexed one at `.../docs-archive`, a search in `docs-archive` was sent to the ephemeral index and failed with "Ephemeral index not found" instead of returning the indexed files. A nested location could also lose to its parent. The innermost location whose folder contains the path should decide.
- The check now compares whole path components and keeps the deepest matching location. The regression `test_search_routing_does_not_match_sibling_folder_prefixes` (`search_test`) failed before the fix with "Ephemeral index not found".

## Creating a tag for files that do not exist leaves the tag behind

- Reproduced on 2026-12-03 in `core/src/ops/tags/create/action.rs` (`action:tags.create.input` with `apply_to`). With an entry UUID that names no file, or an entry ID that does not exist, the action returned an error, but only after it had created and synced the tag, so a retry with a corrected list failed or produced a second tag. A request whose targets do not exist should change nothing.
- Entry targets (IDs and UUIDs) are now resolved and checked before the tag is created, and a missing one is an invalid-input error. The regression `tags_created_with_targets_are_applied_or_not_created_at_all` (`tags_rpc_e2e_test`) failed before the fix because the tags "Ghost" and "Lost" were in the database after the errors.

## Online-only device list returns offline devices

- Reproduced on 2026-12-03 in `core/src/ops/devices/list/query.rs` (`query:devices.list` with `include_offline: false`). The query filtered on the stored `is_online` column and only then set each remote device's online state from the network, so a paired device whose row still said online was listed, marked offline, in a list that should hold online devices only; a connected device whose row said offline was dropped. Only devices that are online after the network check should be listed.
- The query now reads every device and drops the offline ones after the network state is merged. The regression `devices_list_reports_the_current_device_and_filters_offline_ones` (`library_ops_rpc_test`) failed before the fix: the online-only list returned the remote device with `is_online: false`.

## `wing index start --library` indexes into the current library

- Reproduced on 2026-12-03 in `apps/cli/src/domains/index/mod.rs`, `run` (`IndexCmd::Start`). With two libraries and the first one current, `wing index start folder --library <second>` put the second library in the input but sent the request with the current library, and the daemon routes a library action by the request's library, so the path was indexed into the first library. The request should go to the library named by `--library`.
- `IndexCmd::Start` now sends the action through a context set to the chosen library. The regression `index_start_runs_in_the_library_named_by_library` in `apps/cli/src/tests/rpc/reports.rs` failed before the fix because the request carried the first library.

## Interactive sync setup picks the first of two devices with the same label

- Reproduced on 2026-12-03 in `apps/cli/src/util/confirm.rs`, `select`, used by `wing library sync-setup setup` without arguments. With two paired phones of the same name, system and state, choosing the second one set up sync with the first: `select` looked the chosen label up again in the list and returned the first match. The prompt should return the position the user chose.
- `select` now takes the index from inquire's `raw_prompt`. The regression `interactive_sync_setup_joins_the_remote_library_of_the_chosen_device` in `apps/cli/src/tests/rpc/prompts.rs` failed before the fix because the discovery and the setup went to the first phone.

## `wing job monitor --simple` panics on short job ids

- Reproduced on 2026-12-03 in `apps/cli/src/domains/job/mod.rs`, `run_simple_job_monitor`. A job event whose id is shorter than eight bytes, or has a multibyte character across the eighth byte, crashed the monitor with "end byte index 8 is out of bounds". The monitor should print the id, shortened to eight characters when it is longer.
- The monitor now shortens ids with the character-based `short_job_id` that `wing events monitor` already used. The regression `simple_job_monitor_prints_jobs_whose_id_is_shorter_than_eight_bytes` in `apps/cli/src/tests/rpc/monitors.rs` failed before the fix with that panic.

## Creating a library through the CLI context needs a library already selected

- Reproduced on 2026-12-03 in `apps/cli/src/context.rs`, `Context::create_and_switch_to_library`. With no library selected, the helper failed with "No active library selected" before sending anything, because it sent `libraries.create` as a library action. Creating a library is a core action and should work when no library exists yet.
- The helper now sends `libraries.create` as a core action, without a library. The regression `creating_a_library_switches_to_it_only_when_asked` in `apps/cli/src/tests/rpc/context.rs` failed before the fix with that error.

## Closing a library can wait forever for a database connection

- Reproduced on 2026-12-03 in `core/src/infra/job/manager.rs`, `JobManager::shutdown`. The Rust Workspace job of PR #666 was cancelled after 60 minutes in `rpc_validation_contract_test::dispatcher_runs_each_operation_kind_and_logs_the_request`, and the test hung locally in 2 of 40 runs. Each hung run stopped after "Closing job database connection": the job database had been opened about 25 ms earlier, and the pool's `close()` waits until every pooled connection is returned, with no limit. A stack dump showed every SQLite worker idle and the runtime parked, so nothing was ever going to return the connection. Shutdown should finish even when a connection is not returned.
- `infra::db::close_with_timeout` now closes a pool with a 5-second limit and reports a timeout as an error; the job manager and the library use it, and on timeout the dropped pool closes the connections it still holds. The regression `closing_gives_up_when_a_pooled_connection_is_never_returned` holds a pooled connection while closing; with the plain `close()` it failed because closing never finished.

## Compare Folders reports a stopped merge as merged

- Reproduced on 2026-12-03 in `packages/interface/src/components/modals/CompareFoldersModal.tsx`, `apply`. When the trash job for the older copy of a changed file completed with `failed_count: 1`, the merge went on to copy and showed "Merged 1 items". Only a job that did not complete stopped the merge, so the newer copy was then skipped or written next to the old file that was still there. The merge should stop before copying and say why.
- The trash result now goes through `summarizeFileOperation`; any failed item stops the merge with "Merge stopped: 1 older copy could not be moved to the trash" (English and Brazilian Portuguese), and the error text no longer carries an `Error: ` prefix. The regression `stops before copying when the daemon cannot trash an older copy` in `CompareFoldersModal.test.tsx` failed before the fix because the page showed "Merged 1 items".

## Compare Folders hides items that a merge failed or skipped

- Reproduced on 2026-12-03 in `packages/interface/src/components/modals/CompareFoldersModal.tsx`, `apply`. A copy job that completed with `copied_count: 1, failed_count: 1, skipped_count: 1` was counted as a full success and the toast said "Merged 3 items"; a copy job that failed outright reported only a count, without the daemon's error. The user should learn how many items did not arrive, why they failed, and which were skipped.
- Each copy batch is now read with `summarizeFileOperation`: failed and skipped items add to "N items could not be merged", and the toast body lists the failed count, the skipped count (the destination already had that name) and up to five error messages from the job. The singular English strings for this dialog were fixed too ("1 item"). The regressions `reports items that the completed copy job failed or skipped` and `counts every item of a copy job that failed outright and shows its error` failed before the fix ("Merged 3 items"; "1 items could not be merged" with no error text).

## Deleting a selection that names another device deletes nothing and reports success

- Reproduced on 2026-12-03 in `core/src/ops/files/delete/strategy.rs`, `RemoteDeleteStrategy::execute` (`action:files.delete.input`). A permanent delete of a file on this device together with a path on another device should delete the local file and report the other path. The router sends any selection with a remote path to the remote strategy, which grouped paths by `WingPath::device_id()`; that deprecated method always returns `None`, so every path was dropped, the local file stayed on disk and the job completed with 0 deleted and 0 failed. `describe_strategy` used the same method and always counted 0 remote devices.
- The remote strategy now deletes the paths on this device (and cloud paths) through the local strategy, groups the others by `Library::resolve_device_slug`, and reports a path whose device the library does not know as a failure. `describe_strategy` counts devices by slug. The regression `delete_of_a_mixed_selection_removes_local_files_and_reports_unknown_devices` in `core/tests/files_rpc_e2e_test.rs` failed before the fix with the local file still present; `remote_paths_are_counted_per_device` in `core/src/ops/files/delete/routing.rs` covers the description.

## Converting an image decodes it with the target format's handler

- Reproduced on 2026-12-03 in `crates/images/src/lib.rs`, `ImageHandler::convert_image`. `convert_image("logo.svg", "png")` should render the SVG and return the image. The default method passed the file to the handler of the target extension, so the generic `image` decoder read the SVG text and failed with an unsupported format error; every conversion between handler families failed the same way.
- The source handler now decodes the file; the target handler is only checked to exist. The regression `converting_an_svg_reads_it_as_svg` in `crates/images/tests/images.rs` failed before the fix with `Error::Image`.

## A daemon error object reaches `wing-client` callers as "unknown error"

- Reproduced on 2026-12-03 in `crates/wing-client/src/transport.rs`, `TcpTransport::send_request`. The daemon sends errors as `{"Error":{"OperationFailed":"disk full"}}`, a serialized `DaemonError`. The client only read a string there, so the caller got "Daemon error: unknown error" and lost the reason.
- The client now formats a `DaemonError` with its `Display` text, and any other value as JSON. The regression `structured_daemon_errors_keep_their_message` in `crates/wing-client/tests/client.rs` failed before the fix with "Daemon error: unknown error".

## Stopping an actor that ignores the stop request panics

- Reproduced on 2026-12-03 in `crates/actors/src/lib.rs`, `ActorsCollection::stop`. An actor that does not stop within a minute is aborted. The aborted task never marks the actor stopped, so the `assert!` after the wait panicked in the caller and the actor stayed "running" for good. It should abort the task, mark the actor stopped and return.
- `wait_stop_or_abort` now reports an abort, and `stop` then marks the actor stopped and sends the invalidate signal. The regression `an_actor_that_ignores_stop_is_aborted_and_marked_stopped` in `crates/actors/tests/actors.rs` (paused Tokio clock) panicked before the fix with "actor handle finished without setting actor to stopped".

## A restarted actor stops at once because of an old stop request

- Reproduced on 2026-12-03 in `crates/actors/src/lib.rs`, `ActorsCollection::start`. When a run ended without reading the stop request that `stop` sent, the request stayed in the channel, and the next run saw it at its first `check_stop` and stopped right away. A new run should start with no stop pending.
- `start` now drains the stop channel before it spawns the run. The regression `a_restarted_actor_does_not_see_an_old_stop_request` in `crates/actors/tests/actors.rs` failed before the fix with `[false, true]`.

## A plus code with more than one separator is accepted

- Reproduced on 2026-12-03 in `crates/media-metadata/src/exif/geographic/pluscodes.rs`, `PlusCode::try_from`. "++" and "8FVC+222+22" parsed as valid plus codes. An Open Location Code has exactly one `+`.
- The parser now rejects a code without exactly one separator. The regression `plus_codes_with_more_than_one_separator_are_rejected` in `crates/media-metadata/tests/exif.rs` failed before the fix.

## GPS altitude and direction are lost when they are not whole numbers

- Reproduced on 2026-12-03 in `crates/media-metadata/src/exif/geographic/location.rs`, `MediaLocation::from_exif_reader`. EXIF stores `GPSAltitude` and `GPSImgDirection` as rationals, so a camera writes 425.5 m and 270.5 degrees. They were parsed as integers, which failed, so both came back empty; `GPSAltitudeRef` 1 (below sea level) was ignored, so an altitude below sea level would have been positive.
- Both values are now parsed as decimals and rounded to whole numbers, and `GPSAltitudeRef` 1 makes the altitude negative. The regressions `location_reads_coordinates_altitude_and_direction` and `location_below_sea_level_has_a_negative_altitude` in `crates/media-metadata/tests/exif.rs` failed before the fix with a null altitude.

## The date taken of a photo is its last change date

- Reproduced on 2026-12-03 in `crates/media-metadata/src/exif/datetime.rs`, `MediaDate::from_reader`. A photo with `DateTimeOriginal` 2024-05-06 and `DateTime` 2025-01-01 (the date an editor last saved it) got 2025-01-01 as its date taken, because `DateTime` was tried first. The date taken should be `DateTimeOriginal`, then `DateTimeDigitized`, and `DateTime` only when neither is present.
- `TIME_TAGS` and `OFFSET_TAGS` in `exif/consts.rs` now list the tags in that order. The regression `date_taken_prefers_the_original_date_with_its_offset` in `crates/media-metadata/tests/exif.rs` failed before the fix with the 2025 date.

## Bit depth, contrast, saturation and sharpness are always empty

- Reproduced on 2026-12-03 in `crates/media-metadata/src/exif/mod.rs`, `ExifMetadata::from_reader`. These fields were parsed from the EXIF display text, which is "8, 8, 8" for `BitsPerSample` and "soft", "hard" or "normal" for the other three, so the number parse always failed and the fields were `None` for every photo.
- They are now read from the first numeric value of the tag (`ExifReader::get_tag_i32`). The regression `numeric_camera_fields_are_read_from_their_values` in `crates/media-metadata/tests/exif.rs` failed before the fix with `None`.

## The flash of a photo is decoded from the wrong number

- Reproduced on 2026-12-03 in `crates/media-metadata/src/exif/flash/data.rs`, `Flash::from_reader`. The raw EXIF `Flash` value is a bit field, but it was first mapped to a `FlashValue` variant and the variant's position in the enum was decoded as the bit field. A photo whose flash fired (0x01, `FlashValue::Fired`, position 2) came back as not fired with "no return"; auto mode (0x19) came back as mode `Unknown`. The return state also read bits 1-2 value `01`, which EXIF reserves, as "not detected"; "not detected" is `10` (0x04), so a flash with no return (0x0d) had no return state.
- `Flash::from_reader` now decodes the raw value with 0x04 as "not detected", and `Option<Flash>::from(FlashValue)` decodes the variant's EXIF code from the new `FlashValue::code`. The regressions `flash_fields_decode_the_raw_exif_bits` and `reads_camera_and_image_fields` in `crates/media-metadata/tests/exif.rs` failed before the fix.

## A synced media row with a field of the wrong type panics the daemon

- Reproduced on 2026-12-03 in `core/src/infra/db/entities/{image,video,audio}_media_data.rs`, `Syncable::apply_shared_change`. A shared change from a peer with an array where an integer belongs (`iso`, `fps_num`, `audio_sample_rate`, and every other optional field) hit `serde_json::from_value(...).unwrap()` and panicked the task applying sync changes. It should reject that change with an error and write nothing.
- The three entities read optional fields through `entities::sync_field`, which returns `DbErr::Custom("Invalid <field>: …")`; the apply then fails with `ApplyError::DatabaseError` and inserts no row. The cases `image_rejects_a_non_integer_iso`, `video_rejects_a_non_integer_frame_rate` and `audio_rejects_a_non_integer_sample_rate` in `core/tests/database_migration/media_sync.rs` panicked at the `unwrap` before the fix. The change removes the 54 copies of the parse code, so these files have fewer instrumented lines.

## Sync backfill sends rows whose foreign key could not be converted

- Reproduced on 2026-12-03 in `core/src/infra/db/entities/collection_entry.rs`, `Syncable::query_for_sync`. A collection membership whose entry has no UUID cannot be expressed to a peer, and the code logged "Failed to convert FK to UUID" and meant to skip the row. The `continue` only left the loop over foreign keys, so the row was still sent with the local integer `entry_id`, which means nothing on the peer.
- The same loop had the same defect in `wing_group.rs`, `wing_item.rs` and `user_metadata_tag.rs` (`continue`) and in `location.rs` (`break`, with a log line that says "skipping location"); `tag_relationship.rs` was already correct. All five now continue the outer row loop. The regression `collection_backfill_skips_membership_without_a_portable_entry_id` in `core/tests/database_migration/relationships.rs` failed before the fix with two rows, one carrying `entry_id: 1`. The other four entities share the fix but have no dedicated test yet.

## A copy from a content ID fails for every file below a location root

- Reproduced on 2026-12-03 in `core/src/domain/addressing.rs`, `WingPath::resolve_in_job`. A copy job whose source is `content://<id>` of a file at `nested/asset.txt` inside an indexed location should copy that file. Resolution only accepted a location whose root entry was the file itself, so every file below a root failed with "No online instances found for content".
- Resolution now looks for a location on this device whose root is the entry or one of its ancestors, through `entry_closure`. The regression `a_copy_job_resolves_an_indexed_content_id_to_the_local_file` in `core/tests/files_rpc/filesystem.rs` failed before the fix with that error.

## Listing a cloud folder returns the folder itself and its siblings

- Reproduced on 2026-12-03 in `core/src/volume/backend/cloud.rs`, `CloudBackend::read_dir`. Listing `docs` in a bucket that also holds `docs-backup/` should return the children of `docs`. The path had no trailing slash, so the listing was a key prefix: it returned `docs` and `docs-backup` and no children.
- `read_dir` now lists `docs/` and skips the folder's own entry. The regression `cloud_folder_reports_sorted_children_and_truncation` in `core/tests/files_cloud_delete_test.rs` failed before the fix with 2 entries instead of 3.

## Indexed folder listings never report more results

- Reproduced on 2026-12-03 in `core/src/ops/files/query/directory_listing.rs`, `query_indexed_directory_impl`. With `limit: 1` on a folder of two files, `has_more` should be true and `total_count` 2. The count came from the rows after the SQL `LIMIT`, so `total_count` never exceeded the limit and `has_more` was always false; with `limit: 0` the empty page returned a total of 0.
- A `COUNT(*)` with the same filter now gives the total when a limit applies. The regression `indexed_directory_reports_more_results_when_truncated` in `core/tests/files_rpc/browsing.rs` failed before the fix with `has_more: false`.

## Folders first puts symbolic links before folders

- Reproduced on 2026-12-03 in `core/src/ops/files/query/directory_listing.rs`, `query_indexed_directory_impl`. With `folders_first` or `sort_by: type`, folders should come first. The order was `e.kind DESC`, and links (kind 2) sort above folders (kind 1), so a link came before every folder.
- The order is now `(e.kind = 1) DESC`. The regression `indexed_folders_first_keeps_symlinks_with_regular_files` in `core/tests/files_rpc/browsing.rs` failed before the fix with `first-link` ahead of `last-folder`.

## Changing the permissions of a symbolic link fails with an empty error

- Reproduced on 2026-12-03 in `core/src/ops/files/permissions/mod.rs`, `SetPermissionsAction` (`action:files.setPermissions.input`). Calling it on a link, without `recursive`, should explain why nothing changed. `unix::set_mode` skips links on purpose (chmod would change the target), so the report had no change and no failure, and the action returned `ActionError::Internal("")`.
- `validate` now rejects a path that is a symbolic link with a validation error that names it and points to its target. The regression in `core/tests/files_rpc/filesystem.rs`, `permissions_changes_use_mode_bits_and_skip_symlinks`, failed before the fix with an empty error message and checks that the target's mode stays the same.

## Failed storage queries disappear from mobile Browse

- Location `apps/mobile/src/screens/browse/components/LocationsGroup.tsx` and `VolumesGroup.tsx`, in `LocationsGroup` and `VolumesGroup`.
- On Linux with Bun, the Browse component tests reject each storage query with no cached rows. The corresponding group disappears as if the query returned an empty list. Users cannot tell that storage lookup failed or retry it from the group.
- Both components default missing query data to an empty array and return before looking at the query error.
- Keep each group visible on failure, show the query error, and let the user retry the failed request. Keep cached rows visible during a failed refresh.
- Both `BrowseScreen.test.tsx` cases named `shows a retry when the … group cannot load` failed without the fix because the error text was absent.

## Failed jobs queries disappear from mobile Overview

- Location `apps/mobile/src/components/JobManagerPanel.tsx`, in `JobManagerPanel`.
- On Linux with Bun, an Overview component test rejects the jobs query with no cached jobs. Overview hides the panel as if there were no jobs, so users cannot distinguish a failed request from an empty queue.
- The panel reads loading and job data from `useJobs` and ignores its error.
- Display the query error in the jobs panel and keep available jobs visible when the list refresh fails.
- The `OverviewScreen.test.tsx` case `reports a failed jobs query when Overview has no cached jobs` failed without the fix because the error text was absent.

## Explicitly enabled mobile library queries run without a selected library

- Location `apps/mobile/src/client/hooks/useQuery.ts`, in `useLibraryQuery`.
- On Linux with Bun, mounting an enabled library query while the selection is null calls the client once. The hook should wait until a library is selected. The premature request can surface a missing-library error during startup or after clearing the selection.
- The caller options were spread after the computed `enabled` value, letting `enabled: true` override the library guard.
- Apply the library guard after spreading caller options and retain callers' ability to disable a query.
- The `useQuery.test.tsx` case `does not fetch an enabled library query before a library is selected` failed without the fix because the request was sent once. A second case checks the explicit disable and a change of selected library.

## The Explorer column width slider does not resize columns

- Reproduced on 2026-12-03 in `packages/interface/src/routes/explorer/context.tsx`, `setViewSettings`. Moving the column width slider to 304 px left the running Explorer at 256 px. The preferences update accepted the value, but the UI state dispatch did not include column width among its triggers.
- The dispatch now handles column width changes. The regression in `packages/interface/src/routes/explorer/ViewSettings.test.tsx` failed before the fix with the previous width and now verifies the change through the slider.

## Explorer view settings controls have no accessible names

- Reproduced on 2026-12-03 in `packages/interface/src/routes/explorer/ViewSettings.tsx`, `ViewSettingsPanel`. The visible labels were detached from the sliders and preference buttons. Assistive technology could not identify the controls or announce which preferences were on.
- The panel associates the translated labels with their controls and exposes the preference buttons as switches with their current state. The English slider and Brazilian Portuguese switch regressions in `packages/interface/src/routes/explorer/ViewSettings.test.tsx` both failed before the fix because each label returned no control.

## Directory events update the old listing after the sort order changes

- Reproduced on 2026-12-03 in `packages/ts-client/src/hooks/useNormalizedQuery.ts`, `useNormalizedQuery`. Switching the same folder from ascending to descending kept its subscription, but the callback still wrote to the ascending cache. A newly indexed file did not appear in the active listing.
- The active subscription now applies events to the current query key and ignores callbacks after cleanup. The regression in `packages/ts-client/src/hooks/__tests__/useLibraryQuery.enabled.test.tsx` failed before the fix with an empty visible listing after the event.

## Mesh preview uses a URL the desktop WebView cannot fetch

- Reproduced on 2026-12-03 in `packages/interface/src/components/QuickPreview/MeshViewer.tsx`, `MeshViewer`. The preview used the asset URL for both format detection and rendering even when the platform provided a readable media URL. Under the desktop connection policy, format detection and the loader could not read those bytes.
- The viewer resolves the same media URL used by the other preview renderers and cancels work when the file changes. The regression in `packages/interface/src/components/QuickPreview/MeshViewer.test.tsx` failed before the fix because the platform's media resolver was never called.

## A failed PDF stays broken when reopened after another document

- Reproduced on 2026-12-03 in `packages/interface/src/components/QuickPreview/PdfViewer.tsx`, `PdfViewer`. A PDF request returned 404, another PDF loaded, and reopening the first URL returned valid bytes. The viewer still showed the previous failure because it kept the failed URL through the next load.
- The viewer clears the previous failure when a load begins and keeps the observed scroll container mounted during failures. The regression in `packages/interface/src/components/QuickPreview/PdfViewer.test.tsx` failed before the fix with the failure message still visible after the successful retry.

## Preview metadata renders rounded seconds as 0:60

- Reproduced on 2026-12-03 in `packages/interface/src/components/QuickPreview/MetadataPanel.tsx`, `formatDuration`. A 59.6-second audio file showed `0:60` because the formatter rounded seconds after calculating minutes.
- The formatter now rounds the duration before splitting it into minutes and seconds. The regression in `packages/interface/src/components/QuickPreview/quickPreview.test.tsx` failed before the fix and showed the invalid duration in the rendered metadata.

## PasswordInput swallows the input's own keyboard handler

- Reproduced on 2026-12-03 in `packages/wingdrive-primitives/src/Input.tsx`, `PasswordInput`. Pressing Enter should call the handler passed to the input while keeping the event out of app shortcuts. The wrapper stopped propagation but replaced the caller's handler, so input-specific keyboard actions did not run.
- The wrapper now calls the input handler after stopping propagation. The regression in `packages/wingdrive-primitives/src/__tests__/controls.test.tsx` failed before the fix with zero calls to the input handler.

## A promise toast runs its operation twice

- Reproduced on 2026-12-03 in `packages/wingdrive-primitives/src/Toast.tsx`, `PromiseToast`. A factory passed to one toast should run once, but rendering its success state ran the factory again and could repeat the operation or schedule another dismissal. The effect depended on a rest-props object recreated every render.
- The effect uses the individual inputs as dependencies and clears its timeout on cleanup. The regression in `packages/wingdrive-primitives/src/__tests__/Toast.test.tsx` failed before the fix with two factory calls.

## A mixed file-change batch leaves moved files in the old folder

- Reproduced on 2026-12-03 in `packages/ts-client/src/hooks/useNormalizedQuery.ts`, `updateBatchResources`. When a batch moved one file out and another into the same listing, the cached listing contained both. Eviction only ran when every resource was filtered out.
- The updater now evicts cached batch resource IDs absent from the matched resources and then applies the matching updates. The regression in `packages/ts-client/src/hooks/__tests__/useNormalizedQuery.filtered.test.ts` failed before the fix with the stale file still present.

## Normalized queries ignore the daemon's Refresh event

- Reproduced on 2026-12-03 in `packages/ts-client/src/hooks/useNormalizedQuery.ts`, `handleResourceEvent`. The daemon serializes the unit event as the string `"Refresh"`. The handler discarded string events before checking for an object property named `Refresh`, so a daemon refresh left cached data in place.
- The handler now recognizes the string before ignoring other unit events. The typed regression in `packages/ts-client/src/hooks/__tests__/useNormalizedQuery.filtered.test.ts` failed before the fix because the query remained valid.

## Mobile search results do nothing for a file

- Fixed on 2026-12-01 in `apps/mobile/src/app/search.tsx`. The press handler navigated into folders and had a TODO for files. It also left search mode first, which emptied the list. Files now open through the Explorer's file actions, a long press shows the actions, and the results stay.
- Regression in `apps/mobile/src/__tests__/mobileRoutes.test.tsx`.

## The job list freezes when the event subscription is refused

- Fixed on 2026-12-01 in `packages/ts-client/src/hooks/useJobs.ts`. The promise of `subscribeFiltered` had no rejection handler: the list stayed at its first load and the rejection was unhandled. The hook now polls the list every 2 s, asks for the events again after 1 s, 2 s, 4 s up to 30 s, and reads the list once when the subscription is accepted.
- Regressions in `packages/ts-client/src/hooks/__tests__/useJobs.test.tsx`.

## The background sync switch stays on when Android refuses the service

- Fixed on 2026-12-01 in `WingMobileCoreModule.kt`, `WingCoreService.kt` and `apps/mobile/src/hooks/`. `setBackgroundSync(true)` saved the choice before starting the service and ignored a failed start, and the JavaScript side ignored the returned value. The choice is now cleared when the start is refused and the switch shows it with the reason. A service that was accepted but could not enter the foreground keeps the choice, records the reason, and settings show "Background sync is not running".
- Regressions in `apps/mobile/src/hooks/backgroundSync.test.ts`.

## Add Storage cannot retry after an error and can duplicate a cloud volume

- Fixed on 2026-12-01 in `AddStorageModal.tsx`. The error was stored as a form error, which made the form invalid and disabled the submit button until a field changed. For cloud storage a retry then created the volume again, because only the location had failed. The error is now plain state, and the volume already created by the dialog is not created twice.
- Regressions in `AddStorageModal.test.tsx`.

## The duplicates dialog drops the reason of a failed delete

- Fixed on 2026-12-01 in `DuplicatesModal.tsx`. A failed delete was reported as "Error: delete failed" and a cancelled or timed-out scan as `Scan <status>` in English.
- Regressions in `DuplicatesModal.test.tsx`.

## Quick Preview downloads a file of unknown kind twice

- Fixed on 2026-12-01. `ContentRenderer.tsx` fetched the file to see whether it was text and `TextViewer.tsx` fetched it again to show it. The viewer now takes the text already read.
- Regression in `quickPreview.test.tsx`.

## Quick Preview reads a local file for a file on another device

- Fixed on 2026-12-01 in `packages/interface/src/components/QuickPreview/ContentRenderer.tsx`. A file with a physical path on another device went to the text, video, audio and image renderers, which resolved the path on this machine. When the same path existed here, the preview showed that different file. Such a file now gets the details view, and an image shows only its synced thumbnail.
- The regressions in `quickPreview.test.tsx` preview a remote text file whose path exists locally and check that no local bytes are fetched or shown, and that a remote image loads no `asset:` original.

## Thumbnails are ranked by the scale in the variant name

- Fixed on 2026-12-01. `ContentRenderer.tsx` and `routes/explorer/File/Thumb.tsx` parsed `grid@2x` as size 2 and `detail@1x` as size 1. Quick Preview preferred the 512 pixel thumbnail to the 1024 pixel one, and the file thumbnail tied every `@1x` variant and took the first sidecar, so an icon could download a detail image. `thumbnailVariant.ts` now maps each family to its pixels.
- Regressions in `thumbnailVariant.test.ts`, and in `quickPreview.test.tsx` for the image preview.

## The preview window shows Loading forever when the file cannot be loaded

- Fixed on 2026-12-01 in `QuickPreview.tsx`. The loading branch also matched a failed query, so the error branch was unreachable.
- The regression in `quickPreview.test.tsx` makes `files.by_id` fail and checks for the reason.

## Add Storage keeps a risk warning for another folder

- Fixed on 2026-12-01 in `AddStorageModal.tsx`. The warning state survived going back and choosing another folder. The second folder showed the first one's warning, and "Proceed Anyway" added it without showing its own.
- Also fixed there: a drive that could not be tracked failed without a message; the folder picker button had no name; a Windows path gave the whole path as the location name; four `console.log` calls, one on every render.
- Regressions in `AddStorageModal.test.tsx`.

## The daemon screen hides failures and keeps a stale service badge

- Fixed on 2026-12-01 in `hooks/useDaemonStatus.ts` and `DaemonDisconnectedOverlay.tsx`. A failed start, install or removal was only logged. After removing the login service the badge still said Persistent, because the hook had no removal and never cleared `isInstalled`. The 100 ms startup poll also never stopped when the daemon did not come up.
- Regressions in `daemonOverlay.test.tsx`. The end of the fast poll has no test: it needs 45 seconds of fake time.

## Batch rename never explains an empty name or a slash

- Fixed on 2026-12-01. `BatchRenameModal.tsx` compared the planner's error with "Name empty" and "Name contains slash", but `planBatchRename` returned "Name is empty" and "Name contains a slash". The planner now returns typed codes and the dialog maps every code.
- Regression in `fileDialogs.test.tsx`.

## A permanent delete says the file is moved to trash

- Fixed on 2026-12-01 in `DeleteConfirmationModal.tsx`. The trash line was shown for every delete, next to the warning that a permanent delete cannot be undone.
- Regression in `fileDialogs.test.tsx`.
## Mobile lists display failed requests as empty or unavailable data

- Fixed on 2026-12-01. Explorer, Browse, Network, the library switcher, Search and Jobs now show query errors. Explorer, Browse, paired devices and the library switcher offer retry on the affected query.
- The Linux regressions in `ExplorerScreen.test.tsx`, `BrowseScreen.test.tsx`, `NetworkScreen.test.tsx`, `LibrarySwitcherPanel.test.tsx` and `mobileRoutes.test.tsx` distinguish failed requests from empty results and exercise the retry controls.

## Mobile file sharing and device unpairing can fail silently

- Fixed on 2026-12-01. Explorer shows an alert when Android does not open a share sheet. Network displays a failed unpair request and refreshes the peer list.
- The Linux regressions in `ExplorerScreen.test.tsx` simulate a false result from the native share call. `NetworkScreen.test.tsx` confirms the selected peer, rejects the request and checks the alert and refresh.

## Mobile library creation can run twice or replace a newer selection

- Fixed on 2026-12-01 in `LibrarySwitcherPanel.tsx`. A synchronous guard keeps repeated taps from submitting another create. The response selects the new library only while the selection still matches the one at submission.
- The Linux regressions in `LibrarySwitcherPanel.test.tsx` issue two taps in one update and resolve a create after selecting a different library.

## A Settings rename draft can cross library selections

- Fixed on 2026-12-01 in `SettingsScreen.tsx`. The pending dialog belongs to the library selected when naming began and closes when that selection changes.
- The Linux regression in `SettingsScreen.test.tsx` enters a draft, switches the active library and checks that the dialog closes without sending a rename.

## Mobile Settings can hide storage and permission failures

- Fixed on 2026-12-01 in `SettingsScreen.tsx`. Failed cache clearing and a rejected notification permission prompt now show an alert. When the core reset succeeds and clearing local preferences fails, the app shows the error and still restarts.
- The Linux regressions in `SettingsScreen.test.tsx` force each failure through the confirmation or toggle and check the message, restart or native request.

## Mobile Jobs silently ignores failed controls and leaves recent times in English

- Fixed on 2026-12-01. The shared job hook reports unsuccessful or rejected pause, resume and cancel requests to the mobile alert handler. Recent time labels use the locale catalog.
- `useJobs.test.tsx` checks a rejected control and an unsuccessful RPC response. `mobileRoutes.test.tsx` checks the mobile alert, and `jobLogic.test.ts` checks the Portuguese time labels.

## Mobile Search offers folder and location scopes without either context

- Fixed on 2026-12-01 in `search.tsx`. Standalone Search requests the library scope and hides the unsupported scope selectors.
- The Linux regression in `mobileRoutes.test.tsx` enters a query, checks its scope and verifies the folder and location controls are absent.

## Mobile pairing stops scanning after rejecting a QR code

- Fixed on 2026-12-01 in `PairingPanel.tsx`. The camera handler disabled scanning before the pairing parser accepted the payload, so users had to reopen the scanner after scanning an unrelated JSON QR code. The handler now ignores duplicate events after a valid code and keeps the camera active after a rejected scan.
- The Linux regression in `PairingPanel.test.tsx` sends an unrecognized JSON payload, then sends the valid code twice in one callback cycle and checks for one join request.

## Overview shows loading after the initial library query fails

- Fixed on 2026-12-01 in `OverviewScreen.tsx`. A failed library query without cached data entered the loading branch before reaching the error branch.
- The Linux regression in `OverviewScreen.test.tsx` changes the library query from loading to failed and checks that the screen displays the error.

## Mobile client requests and subscriptions survive shutdown incorrectly

- Fixed on 2026-12-01. The mobile transport removed queued and in-flight requests without settling their promises. It now rejects both on shutdown.
- A repeated unsubscribe could remove a different subscriber from the same event stream, and an unsubscribe from before a restart could remove the new stream. Each cleanup now belongs to one registration and one stream. Shutdown also discards registrations still opening.
- Clearing the selected library skipped the event that refreshes the library query context. The client now emits the change with a null library ID.
- The Linux unit regressions in `apps/mobile/src/client/nativeClient.test.ts` exercise the JavaScript client with a simulated native bridge.

## Invalid mobile startup data prevents library selection

- Fixed on 2026-12-01. An unparsable persisted sidebar entry aborted startup before the client could select a library. The mobile startup flow now treats invalid sidebar JSON as a missing selection and chooses an available library.
- The Linux startup regression exercises selection and persistence in `apps/mobile/src/client/nativeClient.test.ts`.

## A mobile QR scan can submit an invalid pairing code

- Fixed on 2026-12-01. A JSON null payload caused property access to throw, so the scanner submitted it as a local word code. Truthy values of the wrong type could also be submitted. The pairing parser now requires a nonempty string in a recognized JSON field and leaves the scanner open for invalid inputs.
- The Linux unit regressions in `apps/mobile/src/components/pairingLogic.test.ts` cover invalid scans, local word codes, and the full relay payload.

## Explorer misses a location root when its stored path ends in a slash

- Fixed on 2026-12-01. A stored `/DCIM/` root failed to match `/DCIM`, allowing an Add Location action for the same root and a paste into the source folder itself. The path comparison now normalizes trailing separators before checking for the root and its descendants.
- The Linux regressions in `apps/mobile/src/screens/explorer/fileLogic.test.ts` and `apps/mobile/src/screens/explorer/hooks/fileActionInputs.test.ts` cover equivalent roots, self-paste, location eligibility, and prefix siblings.

## The coverage report counts Rust test code and skips untested TypeScript files

- Status: fixed on 2026-11-29, Linux, on `a61df8b32`. Re-running `scripts/coverage-report.py` on the artifacts of Coverage run 46242560782 with the new rules moved the core from 64.1% to 59.1%, the CLI from 81.0% to 74.1%, the interface from 75.3% to 13.2% and the mobile app from 100% to 2.6%.
- Location: `scripts/coverage-report.py`, `scripts/coverage-ratchet.py`, `.github/workflows/coverage.yml`.
- Cause: llvm-cov reports the lines of `#[cfg(test)]` modules, and the report counted them as covered production lines (about 18,000 Rust lines). Bun reports only the files a test imports, so 428 frontend files without tests were missing from the denominators. The changed-line gate read the raw reports, with the same two errors. Committed `dist/` bundles counted as package code.
- Fix: the report drops `#[cfg(test)]` items and test module files, adds untested `.ts`/`.tsx` sources as uncovered with an estimate of their executable lines, and leaves out `dist/`, `__tests__/`, `__fixtures__/`, `__mocks__/`, `.spec.` and `.stories.` files. The ratchet reads the report's `merged.lcov`. Floors re-baselined for the new rules.
- Tests: `scripts/tests/test_coverage_report.py`, now run in CI with `test_coverage_ratchet.py`.

## A deleted tag stays in the hierarchy of its parents and children

- Status: fixed on 2026-11-29, Linux, on `88433fa62`. `tags_rpc_e2e_test::tag_hierarchy_queries_follow_parent_links` built Media > Photos > Travel and deleted Photos; `tags.ancestors` of Travel still returned Media.
- Location: `core/src/ops/tags/manager.rs`, `delete_tag`.
- Reproduction: create a chain of three tags, tag a file with the last one, delete the middle tag. Media keeps listing the file through `files.by_tag` with `include_children`, and Travel keeps Media as an ancestor.
- Cause: the delete removed the closure rows of the deleted tag only. The rows that joined its parents to its children stayed.
- Fix: `tag_closure::rebuild` rebuilds the closure from the parent-child links inside the delete's transaction.
- Tests: `tag_hierarchy_queries_follow_parent_links`.

## The closure rebuild after a backfill turns related tags into children

- Status: fixed on 2026-11-29, Linux, on `88433fa62`. A probe linked two tags as `related` and ran `run_post_backfill_rebuilds`; `get_direct_children` then returned the related tag.
- Location: `core/src/infra/db/entities/tag_relationship.rs`, `post_backfill_rebuild`.
- Reproduction: link two tags with `RelationshipType::Related` or `Synonym` on one device and pair a second device. After its backfill, the second device shows the related tag as a child.
- Cause: the rebuild copied every `tag_relationship` row into the closure, whatever its type. Local links add closure rows only for parent-child links.
- Fix: the shared rebuild reads only `parent_child` links.
- Tests: the backfill step of `tag_hierarchy_queries_follow_parent_links`.

## A tag can be made its own parent, or linked twice to the same parent

- Status: fixed on 2026-11-29, Linux, on `88433fa62`. `create_relationship(tag, tag)` returned `UNIQUE constraint failed: tag_closure.ancestor_id, tag_closure.descendant_id`; linking Media to Photos a second time failed the same way.
- Location: `core/src/ops/tags/manager.rs`, `create_relationship`.
- Cause: the cycle check reads ancestors at depth above zero, so a tag is never its own ancestor, and nothing checked for an existing link. The relationship row was written before the closure insert failed, so each attempt left a link that the closure did not reflect.
- Fix: refuse a self link as a circular reference and an existing link as an invalid relationship, before writing anything.
- Tests: `a_tag_cannot_be_its_own_parent`, `tag_hierarchy_queries_follow_parent_links`.

## Removing or deleting a tag does not reach paired devices

- Status: fixed on 2026-11-29, Linux, on `88433fa62`. `sync_rpc_e2e_test::tag_changes_on_alice_reach_bob` failed with `unapply: Bob still sees Some(1) applications of the tag`; a probe found the deleted tag still on Bob 10 seconds later.
- Location: `core/src/ops/tags/unapply/action.rs` and `core/src/ops/tags/delete/action.rs`. Both had a `TODO(sync)` saying so.
- Reproduction: pair two devices, tag a file on one, then remove the tag from the file or delete the tag. The other device keeps the tag on the file, and the deleted tag.
- Cause: neither action sent the deletion. Creating and applying tags did.
- Fix: unapply syncs each removed association, and delete syncs the deleted tag, with `ChangeType::Delete`. The peer's foreign keys drop the tag's applications, links and closure rows.
- Tests: `tag_changes_on_alice_reach_bob`.

## An untracked volume stays on paired devices

- Status: fixed on 2026-11-29, Linux, on `88433fa62`. `sync_rpc_e2e_test::untracking_a_volume_on_alice_removes_it_from_bob` found no tombstone after `volumes.untrack`.
- Location: `core/src/ops/volumes/untrack/action.rs`; `VolumeManager::untrack_volume_matching`.
- Reproduction: pair two devices, track a drive on one and untrack it from the volume menu. The other device keeps listing the drive, and a device that pairs later still receives it.
- Cause: the action deleted the row and wrote no tombstone and no announcement. The manager's path wrote the tombstone but did not announce it.
- Fix: both sync the deletion, which records the tombstone and announces it to connected peers.
- Tests: `untracking_a_volume_on_alice_removes_it_from_bob`, `volume_rpc_e2e_test`.

## Add Storage offers drives the library already tracks

- Status: fixed on 2026-11-29, Linux, on `88433fa62`. `volume_rpc_e2e_test` failed with "a volume is listed as tracked and untracked".
- Location: `core/src/ops/volumes/list/query.rs`, the `UntrackedOnly` filter.
- Reproduction: open Add Storage with the system drive tracked. The drive is offered for tracking again, and `volumes.list` lists it under both `TrackedOnly` and `UntrackedOnly`.
- Cause: the filter trusted the `is_tracked` flag of live volumes, which the volume manager never sets for a library.
- Fix: the filter checks the library's volume rows, as `TrackedOnly` does.
- Tests: `volume_rpc_e2e_test`.

## An interrupted indexing job loses a batch of files when it resumes

- Status: fixed on 2026-11-29, Linux, on `96326729e`. `job_resumption_integration_test` interrupted Content-mode indexing of 4,800 generated files after two Processing progress events, restarted the core and resumed the job. The finished index held 3,800 files.
- Location: `core/src/ops/indexing/phases/processing.rs`, the batch loop of `run_processing_phase`.
- Reproduction: start indexing a folder of more than 1,000 files and quit the daemon, or pause the job, while it reports "Processing". After the resume, the job completes, but the files of the batch it was writing are not in the library until a later rescan finds them.
- Cause: the loop took the batch out of the job state with `pop()` before it wrote it. The interruption rolled back the batch's transaction, and the checkpoint saved the state without the batch.
- Fix: the loop reads the last batch and removes it from the state only after its transaction commits, so a resumed job writes it again. Change detection skips the batches that were already committed.
- Tests: `job_resumption_integration_test` checks the file count and content identities after each resume.

## An interrupted content identification leaves files without a content identity

- Status: fixed on 2026-11-29, Linux, on `96326729e`. The same test, interrupted after two Content Identification events, ended with 89 of 4,800 files without a content identity.
- Location: `core/src/ops/indexing/phases/content.rs`, `run_content_phase`.
- Reproduction: interrupt Content-mode indexing during content identification and resume it. The job completes, but the files of the chunk it was hashing keep no content identity, so duplicate detection, content kinds and thumbnails skip them.
- Cause: the loop drained the chunk of 100 files out of the job state before it hashed and linked them.
- Fix: the chunk stays in the state until it is linked and synced. Linking an entry again reuses its identity, so the repeat is harmless.
- Tests: `job_resumption_integration_test`.

## WASM extensions built with the SDK do not load

- Status: fixed on 2026-11-29, Linux, on `96326729e`. `wasm_extension_test` and `wasm_job_execution_test`, which CI never ran, failed with `unknown import` for `spacedrive.job_checkpoint` on the committed `test_extension.wasm`. Rebuilt from source, the extension failed with `unknown import` for `__wbindgen_placeholder__.__wbindgen_describe`.
- Location: `crates/sdk/Cargo.toml` and `extensions/test-extension/test_extension.wasm`.
- Cause: the committed binary predates the rename of the host module to `wingdrive`. The SDK also turned on uuid's `js` feature on wasm32, which links wasm-bindgen; the extension host provides no wasm-bindgen imports.
- Fix: the SDK uses uuid only as a type, without `v4` and `js`, and the test extension is rebuilt from source. Both tests pass and run in CI.
- Tests: `wasm_extension_test`, `wasm_job_execution_test`.
## Recents and empty-query searches return paths without the file extension

- Status: fixed on 2026-11-29, Linux, on `a7b108e18`. `files_rpc_e2e_test::search_scoped_to_a_location_never_returns_other_locations` saw `work/budget` and `work/report` for `budget.csv` and `report.txt`.
- Location: `core/src/ops/search/query.rs`, `construct_full_path`, used by the search without a text query.
- Reproduction: index a folder, then call `search.files` with an empty query, the request the Recents view sends. Every file's `wing_path` names the entry without its extension, so opening, copying or revealing it from Recents points at a path that does not exist. A search with text builds the path elsewhere and was correct.
- Cause: entries store the extension apart from the name, and `construct_full_path` joined only the name.
- Fix: build the file name from the name and the extension, except for folders.
- Tests: the empty-query step of `search_scoped_to_a_location_never_returns_other_locations`.

## A search scoped to a location returns files from every location

- Status: fixed on 2026-11-29, Linux, on `a7b108e18`. The test found four `report` files for a location that holds two.
- Location: `core/src/ops/search/query.rs`, `execute_fts5_search`, `append_substring_matches` and `no_fts_query`.
- Reproduction: index two locations with files of the same name and run `wing search report --location <id>`, which sends `SearchScope::Location`. The text search, the substring search and the empty-query search ignored the scope, so the results and `total_found` covered the whole library. Fast, Normal and Full modes behaved the same.
- Cause: the `Location` scope fell through to the library-wide SQL; `apply_scope_filter` still had a placeholder for it.
- Fix: the three queries join `entry_closure` on the location's root entry. A location that does not exist matches nothing.
- Tests: `files_rpc_e2e_test::search_scoped_to_a_location_never_returns_other_locations`.

## `files.unique_to_location` never lists a file

- Status: fixed on 2026-11-29, Linux, on `a7b108e18`. The test got an empty list for a location with two unique files.
- Location: `core/src/ops/files/query/unique_to_location.rs`.
- Reproduction: index two locations, where one holds a file with no copy in the other, and call `files.unique_to_location`. The result is always empty.
- Cause: the "content elsewhere" set took every closure row whose ancestor is not the location root. A file's own row and its parent folders inside the location match that test, so every file looked backed up. The query also returned placeholder paths (`/unknown/path/<name>` on a random device), and `total_count` and `total_size` counted only the rows that `limit` kept.
- Fix: compare against entries outside the location's closure subtree, build real paths from the parent folder, and compute the totals before `limit`.
- Tests: `files_rpc_e2e_test::unique_to_location_lists_only_files_without_a_copy_elsewhere`.

## `files.delete` with `recursive: false` deletes a folder and its contents

- Status: fixed on 2026-11-29, Linux, on `a7b108e18`.
- Location: `core/src/ops/files/delete/action.rs`.
- Reproduction: send `files.delete` with `recursive: false` and a folder that holds files. The job deleted the folder and everything in it. The desktop app and `wing` always send `true`, so only other RPC clients reach this.
- Cause: `from_input` kept the flag in `DeleteOptions`, but `execute` built the delete job without it.
- Fix: validation refuses a non-recursive delete of a folder with contents and names it. Files and empty folders still delete.
- Tests: `files_rpc_e2e_test::delete_over_rpc_honours_the_recursive_flag`.
## A paused job never finishes after it is resumed

- Status: fixed on 2026-11-29, Linux, on `a7b108e18`. `library_lifecycle_rpc_test::jobs_pause_resume_and_cancel_through_rpc` waited 60 seconds for a resumed indexing job of 3,000 files; before the step timeouts were added, the run hung for ten minutes.
- Location: `core/src/infra/job/executor.rs`, `run_inner`; `core/src/infra/job/manager.rs`, `resume_job`.
- Reproduction: start an indexing job, pause it with `jobs.pause` and resume it with `jobs.resume`. Both report success and `jobs.info` says `running`, but nothing runs and the job never completes. The job log ends with `Job ... failed: Job was interrupted` right after the pause.
- Cause: `run_inner` computed `Paused` or `Canceled` for an interrupted job and then discarded it, returning the job's raw `Interrupted` error, so the task system finished the task as failed. `resume_job` also only set the status of a job still in memory back to `Running` and never asked the task system to run it again.
- Fix: `run_inner` returns the status it computed and keeps the checkpoint of a paused job. `resume_job` resumes the task before it reports the job as running.
- Tests: `jobs_pause_resume_and_cancel_through_rpc` pauses, checks the `paused` row and `jobs.list`, resumes until the job completes, and cancels a running rescan.

## Folders on removable drives are flagged as system directories

- Status: fixed on 2026-11-29, Linux, on `a7b108e18`.
- Location: `core/src/ops/locations/validate/query.rs`.
- Reproduction: `locations.validate_path` for `/run/media/<user>/USB/Photos` returned `risk_level: high` with "This is a system directory that contains OS files". udisks mounts every removable drive there, so adding a folder from a USB drive showed the system-folder warning. `/var/home/<user>` on Fedora Atomic desktops got the same warning.
- Cause: `/run` and `/var` are in the Linux system list and matched by prefix.
- Fix: paths under `/run/media` and `/var/home` are user storage. `/run/user/...` is still a system directory.
- Tests: `library_lifecycle_rpc_test::location_path_validation_flags_system_folders_but_not_mounted_drives`.

## `libraries.rename` renames the session's library instead of the one named

- Status: fixed on 2026-11-29, Linux, on `a7b108e18`.
- Location: `core/src/ops/libraries/rename/action.rs`.
- Reproduction: send `libraries.rename` with the `library_id` of another library. The library the session has open was renamed, and the output reported the requested id.
- Cause: the action reads `library_id` from the payload but renames the library the action manager resolved from the session.
- Fix: validation refuses a `library_id` that differs from the session's library.
- Tests: `library_lifecycle_rpc_test::library_settings_and_name_round_trip_through_rpc`.

## Opening a library that is already open blames another process

- Status: fixed on 2026-11-29, Linux, on `a7b108e18`.
- Location: `core/src/library/manager.rs`, `open_library`.
- Reproduction: call `libraries.open` with the path of a library this daemon has open. The error was "Library is already in use by another process", so the `already open` branch of the action never ran.
- Cause: the lock file is taken before the check for open libraries, and this process holds that lock.
- Fix: when the lock is held, check whether this process has the library open and report `Library <id> is already open`.
- Tests: `library_settings_and_name_round_trip_through_rpc`.

## O filtro de nuvem omite volumes de provedores gravados como Network

- Estado: corrigido. A reprodução no daemon retornou `Volume is not tracked: fixture-legacy-s3`. Depois da correção, os sete contratos RPC passaram.
- Gatilho: depois do PR #449, um volume de provedor cadastrado no fluxo `volumes.add_cloud` pode aparecer com `volume_type: Network`. O menu filtra apenas `Cloud`, e o RPC de remoção filtra a mesma classificação no banco.
- Causa: o cadastro e a restauração anteriores usavam `Network` tanto para armazenamento de provedores quanto para volumes de rede. O esquema da URI do provedor está presente no ponto de montagem.
- Correção: usar a classificação `Cloud` ou uma identidade de provedor reconhecida na CLI e na seleção do registro SQLite. Classificar novos volumes e backends restaurados como `Cloud`.
- Testes: fixtures de S3 legado, Google Drive, SMB e disco local. Conferir os volumes que podem ser selecionados e a preservação das linhas de volumes e credenciais recusadas.

## Assistente de nuvem oferece discos locais e interpreta a remoção como erro

- Estado: reproduzido em 2026-11-19, Linux, em `b980cc1fd`.
- Local: `apps/cli/src/domains/cloud/setup.rs`, listagem, remoção e retorno de adição. No daemon, `VolumeRemoveCloudAction::execute` usava a remoção genérica sem filtrar a classificação persistida.
- Reprodução: no pseudoterminal, inicie `wing cloud` com um daemon de teste que lista um disco primário e um volume de nuvem. O disco aparece nos menus de nuvem; a opção 1 enviava o fingerprint do disco. Após uma remoção válida com resposta `{"fingerprint": "..."}`, a CLI encerrava com `invalid type: map, expected unit`. A adição de um volume GCS também encerrava o assistente imediatamente após o sucesso.
- Reprodução do daemon: em SQLite descartável, o handler RPC de remoção na nuvem aceitou um volume primário e removeu o registro. A rotina síncrona de credenciais também reproduziu um panic com runtime Tokio de thread única.
- Causa: ambas as telas consultavam todos os volumes rastreados, a resposta da remoção era desserializada como `()` e a adição concluía com `std::process::exit(0)`. O daemon passava o fingerprint à remoção genérica e acessava as credenciais depois, com `block_in_place`.
- Correção: ambos os menus filtram a classificação de nuvem e a remoção lê `VolumeRemoveCloudOutput`. A adição retorna ao menu. O daemon valida a classificação e exclui o volume, as credenciais e registra o tombstone na mesma transação SQLite assíncrona.
- Verificação: quatro cenários no pseudoterminal e o contrato RPC passaram no Linux. A CLI completa passou 566 testes antes da incorporação do lote de integrações. Os testes verificam que o disco local e suas credenciais permanecem no banco e que a remoção de nuvem funciona com runtime Tokio de thread única.

## Undo da lixeira não encontra itens em caminhos com diretório pai por symlink

- Estado: corrigido em 2026-11-12. Reproduzido com `TMPDIR`, `HOME` e `XDG_DATA_HOME` apontando para um diretório por symlink (`file_undo_test`: 3 itens "no longer in the trash"); com a correção os 18 testes passam no mesmo ambiente.
- Local: `core/src/ops/trash/mod.rs`, `newest_ids` e `select`; journal em `core/src/ops/files/delete/job.rs`.
- Reprodução no Linux: execute `file_undo_test` com HOME e XDG temporários cujo caminho passa pelo symlink `target` desta worktree. `undoing_a_trash_restores_the_items` falha com `it is no longer in the trash` para os dois itens livres. Com os mesmos diretórios pelo caminho físico, os 18 testes passam.
- A biblioteca `trash` canonicaliza o pai antes de mover o item, enquanto a busca do journal compara o caminho registrado literalmente com o caminho da lixeira. Não foi demonstrada perda dos itens, que permanecem na lixeira.
- Correção: `trash_location` reproduz o caminho que a lixeira grava (pai canonicalizado mais o nome do item, sem resolver o próprio item). `trashed_ids` e a restauração por caminho comparam por essa forma e devolvem o id sob o caminho do journal. A restauração continua recusando quando há algo no caminho original (checagem do undo) e a biblioteca `trash` recusa colisão no destino físico, então nada é sobrescrito.
- Testes: `ops::trash::tests::trash_location_resolves_a_symlinked_parent_only` e `items_trashed_through_a_symlinked_folder_are_found_and_restored`.
## Hard link TAR segue link simbólico existente no destino

- Estado: corrigido; testes de regressão passaram em 2026-11-12 (`cargo test -p wing-core --lib archive::`).
- Local: `core/src/ops/archive/engine.rs`, `extract_tar`.
- Reprodução: extraia um TAR contendo hard link `copied` para `source` em um destino onde `source` é um link simbólico para um arquivo externo. A implementação anterior abria o alvo com `File::open` e copiava seu conteúdo para `copied`.
- Impacto: conteúdo legível pelo processo pode ser copiado para o destino da extração. A reprodução foi identificada por análise do código e o teste de regressão cobre o caso.
- Correção: rejeitar origens que não sejam arquivos regulares, abrir antes de criar o destino e usar `O_NOFOLLOW` em Unix. A verificação dos diretórios ancestrais ainda depende de verificações por caminho e não garante proteção contra alterações concorrentes do diretório de extração; isso não foi testado.

## Arquivos antigos no cache de arquivos compactados não são removidos

- Estado: corrigido; testes de regressão passaram em 2026-11-12.
- Local: `core/src/ops/archive/browse.rs`, `prune`.
- Reprodução: coloque um arquivo comum antigo na raiz do cache e execute `prune`. A função tentava removê-lo como diretório e deixava a entrada no disco.
- Impacto: entradas comuns antigas permaneciam no cache e geravam avisos repetidos. Não foi identificado um fluxo normal que crie essas entradas.
- Correção: escolher a operação de remoção pelo tipo da entrada, sem seguir links simbólicos ao decidir como removê-la.

## Avisos do Clippy nos testes de menus de serviço

- Estado: corrigido localmente; `cargo clippy --locked -p file-opening-linux --all-targets -- -D warnings` passou.
- Local: `apps/tauri/crates/file-opening-linux/src/service_menus.rs`.
- Quatro testes clonando valores para construir slices unitários geravam `cloned_ref_to_slice_refs`. Eles agora usam `std::slice::from_ref`, sem alterar o comportamento testado.

## Vazamento de memória ao obter nome de sidecar

- Estado: corrigido localmente. `file_name` retorna `Cow`: empresta nomes físicos e de nuvem e possui a string gerada para sidecar. O teste de endereçamento cobre as duas formas; não houve medição de memória em execução prolongada.
- Local: `core/src/domain/addressing.rs`, `WingPath::file_name`, variante `Sidecar`.
- Reprodução: crie um `WingPath::sidecar` e chame `file_name()` repetidamente. Cada chamada executa `format!(...).into_boxed_str()` e `Box::leak`, inclusive quando o resultado é descartado.
- Resultado: cada chamada mantém a alocação pelo restante do processo. Chamadas repetidas podem aumentar a memória do daemon sem limite.
- Correção: o retorno agora é `Option<Cow<'_, str>>`, e os chamadores internos foram ajustados. Essa é uma mudança na API Rust para consumidores externos.

## Entrada inválida pode causar panic no caminho de sidecar do desktop

- Estado: corrigido localmente e testado chamando a função de comando diretamente, sem iniciar o runtime Tauri.
- Local: `apps/tauri/src-tauri/src/files.rs`, `get_sidecar_path`.
- Reprodução: após resolver uma biblioteca existente, invoque o comando com `content_uuid` menor que quatro bytes, por exemplo `"a"`, ou com caracteres multibyte que cruzem os índices 2 ou 4.
- Resultado: os slices `content_uuid[0..2]` e `[2..4]` causam panic em vez de retornar erro; o comportamento observado no processo hospedeiro depende de como a chamada Tauri trata esse panic.
- Correção: validar e normalizar o UUID antes de procurar a biblioteca. O teste cobre strings curtas, Unicode, UUID inválido e normalização de UUID válido.

## Junção de caminhos de nuvem duplica separador

- Estado: corrigido localmente; teste `cloud_join_does_not_duplicate_separators` em `core/tests/addressing_contract_test.rs` aprovado.
- Local: `WingPath::join` em `core/src/domain/addressing.rs`.
- Reprodução: junte `s3://photos/2026/` com `/image.jpg`. A saída é `s3://photos/2026//image.jpg`, em vez de `s3://photos/2026/image.jpg`.
- Impacto: a chave resultante pode identificar outro objeto no armazenamento de nuvem. Não foi verificado um fluxo de interface que produza essa combinação.
- Correção: remover uma barra no encontro dos componentes e tratar o caminho vazio da raiz. Barras adicionais na chave são preservadas.

## Validador de cor aceita caracteres não hexadecimais

- Estado: corrigido localmente; teste `space_color_rejects_non_hex_characters` em `core/tests/space_contract_test.rs` aprovado.
- Local: `Space::validate_color` em `core/src/domain/space.rs`, usado pelas ações de criação e atualização de espaços.
- Reprodução: `Space::validate_color("#zzzzzz")` retorna `true`; a função verifica apenas o prefixo e o tamanho.
- Impacto: as ações podem aceitar uma cor que não representa um valor hexadecimal válido. O resultado visual não foi verificado.
- Correção: exigir seis dígitos hexadecimais ASCII após o prefixo `#`.

## Limite de nome de tag conta bytes como caracteres

- Estado: corrigido localmente; teste `tag_name_limit_counts_unicode_characters` em `core/tests/tag_validation_contract_test.rs` aprovado.
- Local: `TagValidator::validate_tag_name` em `core/src/ops/tags/validation/tag_validator.rs`.
- Reprodução: um nome com 128 caracteres `é` é rejeitado por exceder 255, pois ocupa 256 bytes em UTF-8. A mensagem informa um limite de 255 caracteres e a função aceita Unicode.
- Impacto: nomes com caracteres multibyte atingem o limite antes dos nomes ASCII. O uso efetivo desse validador no fluxo de criação ainda não foi demonstrado.
- Correção: contar até 255 valores escalares Unicode, em linha com a mensagem de caracteres. A entrada da ação de criação também foi corrigida, incluindo o limite de namespace e a validação hexadecimal da cor. O teste cobre 128, 255 e 256 caracteres multibyte; grafemas compostos podem conter mais de um valor escalar.

## Criação de tag atribuía a biblioteca como dispositivo criador

- Estado: corrigido localmente; reproduzido e validado em `test_tag_creation_and_application_with_events`.
- Local: `core/src/ops/tags/create/action.rs`, `CreateTagAction::execute`.
- Antes: a ação preenchia `created_by_device` e a origem das aplicações iniciais com `library.id()`, em vez do identificador do dispositivo.
- Correção: obter o ID do `device_manager` do contexto e retornar erro caso não esteja disponível. O teste integrado verifica o ID persistido contra o dispositivo do fixture.
- Limite: a alteração não migra registros já gravados com ID incorreto.

## Busca não encontrava uma tag somente pelo alias

- Estado: corrigido localmente; reproduzido e validado em `searches_aliases_and_respects_namespace_and_type_filters`.
- Local: `core/src/ops/tags/manager.rs`, `TagManager::search_tags`.
- Antes: quando a busca textual no nome não retornava IDs, a função retornava antes de consultar os aliases. Uma tag chamada `Project` com alias `uniquealias` não aparecia ao buscar `uniquealias`.
- Correção: prosseguir com a busca por aliases mesmo quando a busca inicial está vazia. O teste também verifica namespace, tipo e resultado ausente.

## Import rejeitava exports de location anteriores ao fork

- Estado: corrigido em 2026-11-13.
- Local: `core/src/ops/locations/import/action.rs`.
- Reprodução: importar um export com o cabeçalho antigo (`wing_branding::LEGACY_APP_NAME`). A troca de nomes do rebrand transformou a checagem em duas comparações com o cabeçalho novo, e o import falhava com "File is not a valid WingDrive location export". O teste de compatibilidade também substituía o cabeçalho por ele mesmo e não detectava o problema.
- Correção: aceitar os cabeçalhos com `APP_NAME` e `LEGACY_APP_NAME`; o teste agora monta um cabeçalho legado de verdade e confere que a troca aconteceu.

## Aviso de incompatibilidade futura em dependência Rust

- Estado: confirmado na compilação instrumentada, sem falha de build atual.
- Dependência: `proc-macro-error2` 2.0.1, `src/lib.rs:494` no pacote da dependência.
- O compilador avisa que o reexport público de `proc_macro`, declarado privado, será rejeitado por uma versão futura do Rust (`E0365`, issue rust-lang/rust#127909).
- Avaliar atualização ou correção da dependência e conferir a árvore de dependências antes de alterar o lockfile. O aviso não identifica um erro de código próprio do WingDrive.

## Harness removia diretórios de teste com nomes fixos

- Estado: corrigido localmente; os testes de preflight, incluindo isolamento, passaram com `HOME` e `XDG_CONFIG_HOME` temporários.
- Local: `core/tests/helpers/test_data.rs`, `TestDataDir::with_mode`.
- Reprodução anterior no Linux: duas instâncias com o mesmo nome usavam o mesmo diretório em `/tmp` ou `HOME`, e a nova instância removia o caminho antes de criá-lo.
- Impacto: execuções simultâneas podiam apagar os dados umas das outras, assim como qualquer conteúdo preexistente naquele caminho.
- Correção: cada instância usa um UUID e cria seu próprio diretório de forma exclusiva, sem remover um diretório anterior. O teste `test_data_directories_are_unique_and_clean_up_independently` verifica a separação e a limpeza independente.

## Servidor de mídia do desktop anunciava bytes inexistentes

- Estado: corrigido; testes em `apps/tauri/src-tauri/src/server/tests/mod.rs` aprovados.
- Local: `apps/tauri/src-tauri/src/server.rs`, `serve_file` e `parse_range`.
- Reprodução anterior: um arquivo vazio sem `Range` respondia `Content-Length: 1` sem corpo; `Range: bytes=0-` no mesmo arquivo recebia `206` em vez de `416`; `Range: bytes=6-2` num arquivo não vazio recebia `206` com intervalo invertido.
- Correção: arquivo vazio anuncia comprimento zero; intervalo sobre arquivo vazio retorna `416` com `Content-Range: bytes */0`; intervalo invertido é ignorado e recebe a resposta completa, como os demais intervalos malformados.
- Limite: um caso passa pelo roteador HTTP real em loopback com token e intervalo; os demais chamam os handlers diretamente. Não houve validação no player da interface.

## Rótulo de montagem GVFS decodificava escape incompleto

- Estado: corrigido; testes em `apps/tauri/src-tauri/src/gvfs/tests/mod.rs` aprovados.
- Local: `apps/tauri/src-tauri/src/gvfs.rs`, `percent_decode`.
- Reprodução anterior: `user%A` virava `user` seguido de quebra de linha, pois a função aceitava um único dígito hexadecimal após `%`.
- Correção: decodificar só escapes com dois dígitos hexadecimais ASCII e preservar os demais caracteres. UTF-8 em escapes válidos continua funcionando.
- Limite: sem montagem GVFS real nem execução de `gio`.

## Instâncias nomeadas distintas compartilhavam o nome D-Bus

- Estado: corrigido; teste `valid_instance_names_do_not_collide_on_the_session_bus` aprovado.
- Local: `apps/tauri/src-tauri/src/launch.rs`, `single_instance_id`.
- Reprodução anterior: `work-a`, `work_a`, `work_2da`, `café` e `cafê`, todos aceitos por `WINGDRIVE_INSTANCE`, geravam só três IDs. Uma abertura podia ir para a instância errada.
- Correção: cada byte não alfanumérico vira `_` seguido de dois dígitos hexadecimais, inclusive o próprio `_`. A instância padrão e nomes só com letras e números ASCII mantêm o ID. Um nome Unicode de 64 bytes continua um nome D-Bus válido.
- Compatibilidade: instâncias com hífen, sublinhado ou Unicode mudam de nome D-Bus. Uma instância de versão anterior já aberta não recebe a abertura de uma versão nova com o mesmo nome. Não houve teste entre versões.

## URI de lançamento aceitava escape percentual com sinal

- Estado: corrigido; teste `file_uri_rejects_signed_percent_escapes` aprovado.
- Local: `apps/tauri/src-tauri/src/launch.rs`, `percent_decode`.
- Reprodução anterior: `file:///tmp/%+A` era aceito como caminho com quebra de linha, pois `u8::from_str_radix` aceita o sinal `+`.
- Correção: rejeitar escape que não tenha exatamente dois dígitos hexadecimais ASCII.

## Caminho de sidecar do desktop aceitava segmentos com `..`

- Estado: corrigido na revisão; teste `sidecar_segments_that_could_leave_the_content_folder_return_an_error` aprovado.
- Local: `apps/tauri/src-tauri/src/files.rs`, `get_sidecar_path`.
- Reprodução anterior: com UUID válido, `variant = "../../etc/passwd"` ou `kind = "../thumb"` gerava um caminho fora da pasta do conteúdo. O servidor de mídia já rejeitava esses segmentos; o comando IPC não.
- Correção: o comando usa a mesma validação do servidor (`valid_sidecar_segments`) antes de montar o caminho.
- Limite: o comando só devolve o caminho; não foi verificado se algum fluxo da interface lê o arquivo resultante.

## Cópia e movimentação de pastas seguiam links simbólicos

- Estado: corrigido; os quatro casos de `core/tests/copy_symlink_test.rs` falhavam antes da correção e passam depois.
- Local: `core/src/ops/files/copy/strategy.rs`, `copy_file_streaming` (percurso da pasta) e `get_path_size`, usado por `LocalMoveStrategy`.
- Reprodução anterior: uma pasta com `self -> .`, um link para outra pasta e um link quebrado. Cópia com `CopyMethod::Streaming` ou `Atomic` terminava sem falhas, mas `dest/source/self` virava uma pasta real com cópias aninhadas da própria pasta até a resolução de links falhar, e o link quebrado sumia sem erro. A movimentação `Atomic` da mesma pasta falhava com `No such file or directory`, pois o cálculo de tamanho seguia o link quebrado.
- Impacto: a cópia gravava dados que não estavam na seleção (o conteúdo do alvo de cada link) e repetia a pasta dentro dela mesma. O job informava sucesso.
- Correção: no Unix, o percurso recria cada link com o mesmo alvo em vez de segui-lo, e o tamanho usa `symlink_metadata`. A movimentação em streaming continua apagando a origem sem tocar no alvo dos links.
- Limite: Windows mantém o comportamento anterior, sem teste. Links no topo da seleção (o link selecionado em si) não mudaram. `FileCopyJob::get_path_size` e `count_files_in_path` ainda seguem links para estimar progresso; ver Melhorias sugeridas.

## Exclusão permanente falhava em link simbólico quebrado

- Estado: corrigido; `permanent_delete_removes_links_without_following_them` em `core/tests/delete_strategy_test.rs` falhava antes da correção e passa depois.
- Local: `core/src/ops/files/delete/strategy.rs`, `LocalDeleteStrategy::permanent_delete` e `get_path_size`.
- Reprodução anterior: `permanent_delete` em um link que aponta para um caminho inexistente retornava `No such file or directory (os error 2)` e o link ficava no disco.
- Correção: ler o próprio link com `symlink_metadata` e removê-lo com `remove_file`. O tamanho liberado de um link passa a ser o do link, não o do alvo. O teste confirma que os alvos de links para arquivo e pasta continuam intactos.
- Limite: o modo lixeira (`trash::delete`) não foi testado com links quebrados.

## Revelar arquivo no Linux enviava URI sem codificação

- Estado: corrigido; `reveal_uri_round_trips_paths_with_reserved_characters` em `apps/tauri/src-tauri/src/files/tests/mod.rs` falhava antes da correção e passa depois.
- Local: `apps/tauri/src-tauri/src/files.rs`, `reveal_path` no Linux, agora via `reveal_uri`.
- Reprodução anterior: o comando montava `file://{caminho}` sem codificar. `/tmp/100%20off.txt` virava `/tmp/100 off.txt` ao decodificar, `notes#1.txt` perdia `#1.txt` como fragmento e `what?.txt` virava consulta.
- Impacto: "Mostrar na pasta" pedia ao gerenciador de arquivos um item diferente ou inexistente. O fallback abre a pasta pai só quando a chamada D-Bus falha.
- Correção: gerar a URI com `Url::from_file_path`, que codifica o caminho como o lado receptor (`filemanager1.rs`) decodifica.
- Limite: sem chamada D-Bus real nem gerenciador de arquivos no teste.

## Entrada de autostart não escapava o caminho do executável

- Estado: corrigido; `autostart_entry_escapes_launcher_paths_for_the_exec_key` em `apps/tauri/src-tauri/src/background.rs` falhava antes da correção e passa depois.
- Local: `apps/tauri/src-tauri/src/background.rs`, `autostart_entry`.
- Reprodução anterior: com o executável em `/opt/100%d/a\b"c$d`e/WingDrive`, a linha `Exec` saía com `%d` sem escape, `\` duplicado só uma vez e `$` e `` ` `` sem barra. Pela Desktop Entry Specification, `%d` é um código de campo removido na expansão, e um `\` literal entre aspas exige quatro barras no arquivo.
- Impacto: "Iniciar com o sistema" gravava um comando que apontava para outro caminho quando o AppImage ou o executável ficava num caminho com esses caracteres.
- Correção: aplicar a regra de aspas do `Exec` (`"`, `` ` ``, `$` e `\` com barra), depois duplicar as barras pelo escape de string e trocar `%` por `%%`.
- Limite: o teste compara com a especificação; não houve sessão gráfica executando a entrada.

## Configuração do app tratava mudança de caixa como alteração

- Estado: corrigido; `same_value_in_another_case_is_not_a_change` e `validation_rejects_each_invalid_field` em `core/tests/app_config_action_test.rs` falhavam antes da correção e passam depois.
- Local: `core/src/ops/config/app/update.rs`, `UpdateAppConfigAction::validate` e `execute`.
- Reprodução anterior: com `log_level` salvo como `warn` e tema `nord`, enviar `WARN` e `Nord` respondia `Updated: log_level, theme` com `requires_restart = true`, gravava o arquivo e emitia `ConfigChanged`, embora o valor salvo continuasse igual. Enviar `wingbot_base_url = "/"` (então `spacebot_base_url`) passava na validação e salvava uma URL vazia, pois a barra final é removida depois.
- Correção: comparar nível de log e tema já em minúsculas, como são gravados, e validar a URL do Spacebot depois de remover as barras finais.
- Limite: o teste chama a ação direto com o contexto do harness, sem RPC nem interface.

## Job de cópia substituía item criado depois da confirmação

- Estado: corrigido; `copy_without_a_policy_keeps_a_file_that_appeared_after_the_check` em `core/tests/copy_conflict_test.rs` falhava antes da correção e passa depois.
- Local: `core/src/ops/files/copy/job.rs`, decisão de conflito do `FileCopyJob`.
- Reprodução anterior: um job sem política de conflito e com `overwrite = false` copiava `report.txt` sobre um `report.txt` já existente no destino, com `Streaming` e `Atomic`. O arquivo original virava o novo conteúdo e o job contava a cópia como bem-sucedida.
- Impacto: a ação de cópia pergunta sobre conflitos antes de enfileirar o job, mas o job roda depois. Dois jobs na fila para a mesma pasta, ou outro programa criando o mesmo nome nesse intervalo, levavam à substituição sem pergunta. O campo `CopyOptions::overwrite` não era lido pelo job.
- Correção: um conflito sem política só é substituído com `overwrite = true`; caso contrário, aquele item falha com `Destination already exists` e os demais seguem. A mesma entrada no disco, comparada sem seguir links, não conta como conflito, para manter renomeações só de maiúsculas em volumes que ignoram caixa.
- Limite: um job retomado depois de interrupção, com uma pasta parcialmente copiada no destino e sem política, agora falha nessa pasta em vez de completá-la por cima. Não houve teste de retomada nem de volume que ignora caixa.

## Renomear para um nome existente movia o item para dentro da pasta

- Estado: corrigido; `rename_onto_an_existing_folder_does_not_move_into_it`, `rename_onto_an_existing_file_fails_and_keeps_both` e `renaming_a_link_to_its_target_name_keeps_the_target` em `core/tests/copy_conflict_test.rs`.
- Local: `core/src/ops/files/copy/job.rs` (destino do `MoveMode::Rename`) e `core/src/ops/files/rename/action.rs`, que não verifica se o nome novo já existe.
- Reprodução anterior: renomear `notes.txt` para `docs`, sendo `docs` uma pasta existente, movia o arquivo para `docs/notes.txt` e reportava `moved_count = 1`. Renomear `draft.txt` para `final.txt` existente resolvia o destino como o próprio `draft.txt`, não fazia nada e também reportava sucesso.
- Correção: a renomeação usa o caminho pedido como destino exato, sem a regra de soltar dentro de pasta; com a correção do conflito acima, um nome ocupado falha e mantém os dois itens.
- Limite: a ação de renomear continua sem validar o nome antes de criar o job; o erro aparece no resultado do job.

## Testes do task-system dependiam da ordem de execução

- Estado: corrigido; `cargo test -p wing-task-system --test integration_test` passou três vezes seguidas com 10 testes.
- Local: `crates/task-system/tests/integration_test.rs`, `many_pauses_test`.
- Reprodução anterior: na execução de `scripts/coverage-rust.sh` de 2026-11-06, 9 dos 10 testes falharam. `many_pauses_test` instalava um subscriber global de tracing; quando rodava antes dos testes com `#[traced_test]`, o primeiro deles parava com `a global default trace dispatcher has already been set` e os demais com `Once instance has previously been poisoned`.
- Correção: `many_pauses_test` também usa `#[traced_test]`, sem alterar `RUST_LOG` nem instalar subscriber global.
- Limite: só afeta o runner de cobertura, que testa os crates compartilhados; o CI normal não roda essa suíte.

## Verificação de checksum da cópia nunca detectava erro

- Estado: corrigido; `written_file_check_reads_the_destination_back` em `core/src/ops/files/copy/strategy.rs`.
- Local: `copy_single_file_with_offset`, usado pela cópia em streaming com `verify_checksum`.
- Antes: os dois hashers recebiam o mesmo bloco lido da origem, então a comparação era sempre igual.
- Correção: depois do `sync_all`, `verify_written_file` relê o destino do disco e compara com o hash da origem. Diferença remove a cópia e retorna `InvalidData`.
- Limite: o teste corrompe o destino diretamente; não simula falha de hardware nem cache do sistema de arquivos.

## Estimativa de progresso da cópia seguia links

- Estado: corrigido; `totals_count_inner_links_once_without_following_them` em `core/src/ops/files/copy/job.rs`.
- Local: `FileCopyJob::get_path_size` e `count_files_in_path`, agora em `tree_totals`.
- Antes: um link para `/` dentro da seleção percorria o disco inteiro e um link para uma pasta ancestral não terminava, antes mesmo de a cópia começar.
- Correção: o caminho selecionado continua sendo seguido; links dentro dele contam como um item do próprio tamanho, como a cópia os recria.

## Limite de nome na renomeação usava a unidade errada

- Estado: corrigido; `length_limit_uses_the_platform_unit` em `core/src/ops/files/rename/validation.rs`.
- Antes: contava bytes em todas as plataformas e a mensagem dizia caracteres. No Windows, cujo limite é de 255 unidades UTF-16, 128 `é` eram recusados.
- Correção: bytes no Linux e no macOS, unidades UTF-16 no Windows; a mensagem nomeia a unidade.
- Limite: o caso do Windows só roda no CI do Windows.

## Nome alternativo perdia bytes fora de UTF-8

- Estado: corrigido; `free_name_keeps_bytes_that_are_not_utf8` em `core/src/ops/files/plan.rs`.
- Local: `next_free_name`, usado pela política "manter os dois".
- Antes: `to_string_lossy` trocava esses bytes por `U+FFFD`, então `caf\xff.txt` virava `caf� (1).txt`.
- Correção: o nome é dividido nos bytes do `OsStr`, junto ao `.` ASCII, e o número entra sem converter o restante.

## Renomear para um nome ocupado só falhava dentro do job

- Estado: corrigido; `rename_action_refuses_a_taken_name_before_queueing_a_job` em `core/tests/copy_conflict_test.rs`.
- Local: `FileRenameAction::validate`.
- Antes: a ação aceitava o nome e o erro só aparecia no resultado do job.
- Correção: a validação recusa um nome já usado por arquivo, pasta ou link, com `field = "new_name"`. Uma renomeação só de maiúsculas que encontra o próprio item continua aceita.

## Descoberta de servidores ignorava `Host=nome` no ssh config

- Estado: corrigido; caso novo em `ssh_config_lists_concrete_hosts` (`apps/tauri/src-tauri/src/network_discovery.rs`).
- Antes: só `Host nome` era lido; `Host=nome` e `Host = nome`, aceitos pelo OpenSSH, eram ignorados.

## Teste do daemon do desktop ignorava `CARGO_TARGET_DIR`

- Estado: corrigido em `start_daemon_integration_tests::workspace_daemon_binary`.
- Antes: procurava `wing-daemon` só em `<workspace>/target`, e falhava num worktree que compila em outro diretório.

## Testes de lixeira usavam a lixeira real

- Estado: corrigido em `core/tests/delete_strategy_test.rs`; caso novo `trash_moves_a_dangling_link_into_the_isolated_trash`.
- Antes: `trash::delete` real num arquivo de `/tmp` deixava itens em `/tmp/.Trash-<uid>` ou na lixeira do usuário.
- Correção: `XDG_DATA_HOME` aponta para uma pasta temporária, e os arquivos ficam no mesmo volume. O caso novo confirma que um link quebrado vai para a lixeira como link, sem seguir o alvo.

## Achados do teste real em 2026-11-06

Encontrados ao rodar as correções num daemon isolado e no app Tauri de verdade. Os testes unitários anteriores chamavam a estratégia ou o job direto e não passavam por estes caminhos.

### Ação de cópia falhava numa pasta com link quebrado

- Estado: corrigido; `copy_action_queues_a_folder_with_a_dangling_link` em `core/tests/copy_symlink_test.rs`.
- Local: `core/src/ops/files/copy/action.rs`, `calculate_totals`.
- Reprodução: `files.copy` pelo RPC numa pasta com um link quebrado respondia `Failed to read metadata: No such file or directory` antes de criar o job. A correção dos links no job nunca era alcançada pela interface nem pelo CLI.
- Correção: a ação usa a mesma contagem do job (`tree_totals`), que não segue links internos e conta um link quebrado selecionado como um item.

### Job de exclusão dizia que um link quebrado não existia

- Estado: corrigido; `delete_job_removes_a_selected_dangling_link` em `core/tests/copy_symlink_test.rs`.
- Local: `core/src/ops/files/delete/job.rs`, `validate_targets`.
- Reprodução: `files.delete` permanente num link quebrado terminava com `Target does not exist`, embora `permanent_delete` já soubesse removê-lo.
- Correção: verificar a existência com `symlink_metadata`.

### Caminho de sidecar ignorava a instância do app

- Estado: corrigido; `sidecar_path_uses_the_given_data_directory` em `apps/tauri/src-tauri/src/files/tests/mod.rs`.
- Local: `apps/tauri/src-tauri/src/files.rs`, `get_sidecar_path`.
- Reprodução: com `WINGDRIVE_INSTANCE` ou `WINGDRIVE_DATA_DIR`, o comando procurava bibliotecas no diretório padrão e respondia `Failed to read libraries directory`.
- Correção: usar o diretório de dados do daemon da janela (`DaemonState::data_dir`), o mesmo do servidor de mídia.

### "Mostrar na pasta" nunca selecionava o arquivo no Linux

- Estado: corrigido; `show_items_argument_is_a_gvariant_string_array`, e validado com um serviço `FileManager1` no barramento de teste.
- Local: `apps/tauri/src-tauri/src/files.rs`, `reveal_path`.
- Reprodução: o `gdbus call` recebia a URI como texto solto, mas `ShowItems` espera um array (`as`). O `gdbus` recusava com `Erro ao analisar o parâmetro 1 do tipo "as"` e o app sempre caía no fallback de abrir a pasta pai.
- Correção: passar `['<uri>']` em texto GVariant, com `\` e `'` escapados.

### "Mostrar na pasta" ficava pendente com o fallback

- Estado: corrigido; `reveal_fallback_does_not_wait_for_the_folder_opener` falhava antes (`reveal waited 30s`) e passa depois.
- Reprodução: sem `FileManager1`, o `xdg-open` abriu o `kitty` e só retornou quando a janela fechou; o comando ficou pendente por minutos.
- Correção: o fallback roda em segundo plano e só registra falhas no log.

### Autostart rejeitado com `%` no caminho

- Estado: corrigido; `autostart_entry_escapes_launcher_paths_for_the_exec_key` atualizado.
- Reprodução: a entrada seguia a especificação, mas o GLib (`gio launch`, autostart do GNOME) e o `systemd-xdg-autostart-generator`, que este sistema usa, procuram o programa antes de converter `%%` em `%` e recusavam a entrada.
- Correção: com `%` no caminho, o `Exec` começa por `/usr/bin/env`. Validado executando a entrada gerada pelo app com `gio launch` e como unit gerada pelo systemd.
- Limite: o gerador do systemd interpreta `\`, `$` e `` ` `` de forma diferente da especificação. Caminhos com esses caracteres funcionam no GLib, não no systemd.

## Achados da suíte de falhas de cópia em 2026-11-10

`core/tests/copy_failure_test.rs` roda o job de cópia contra cancelamento, falha no meio e itens fora do comum. Seis dos doze casos iniciais falharam; a checagem pelo CLI num daemon isolado achou o sétimo item.

### Cancelar uma sobrescrita destruía o arquivo anterior

- Estado: corrigido; `cancelled_overwrite_keeps_the_previous_file`.
- Local: `core/src/ops/files/copy/strategy.rs`, `copy_single_file_with_offset` e `FastCopyStrategy`.
- Reprodução anterior: copiar `stream.bin` sobre um `stream.bin` existente com `overwrite = true` e cancelar no meio. `File::create` truncava o destino antes de ler a origem, e o cancelamento apagava o parcial. Sobrava nada: nem o conteúdo antigo, nem o novo.
- Correção: cada arquivo é escrito como `.wing-part-<id>` na pasta de destino e renomeado ao terminar. Erro ou cancelamento remove o temporário. A cópia `Atomic` (`std::fs::copy`) segue o mesmo caminho.
- Limite: um daemon morto no meio da cópia deixa um `.wing-part-*` na pasta. Não há limpeza automática.

### Cópia cancelada terminava como concluída com uma falha

- Estado: corrigido; `cancelled_copy_leaves_no_partial_file`.
- Local: `core/src/ops/files/copy/job.rs`, tratamento do erro da estratégia.
- Reprodução anterior: cancelar um job durante um arquivo grande. A estratégia consumia o pedido de interrupção e devolvia um erro comum; o job contava o item como falha e seguia para os próximos itens do lote. O resultado era `Completed` com `failed_count = 1`. Pausar tinha o mesmo efeito.
- Correção: o erro da estratégia carrega a marca de interrupção (`is_interruption`) e o job devolve `JobError::Interrupted`, que o executor trata como cancelado ou pausado.

### `preserve_timestamps` não era lido

- Estado: corrigido; `copies_keep_content_and_modification_time` e `timestamps_are_new_when_the_option_is_off`.
- Reprodução anterior: toda cópia saía com a data do momento da cópia, com a opção ligada (o padrão) ou desligada. Só a movimentação por rename mantinha a data.
- Correção: depois de cada item copiado, o job aplica a data de modificação da origem a arquivos e pastas do destino. Falha nessa etapa só vai para o log.
- Limite: data de acesso e de criação não são copiadas; links ficam com a data em que foram recriados. No Windows, pastas podem manter a data nova.

### Link selecionado era seguido, e link quebrado derrubava o job

- Estado: corrigido no Unix; `a_selected_link_is_copied_and_moved_as_a_link` e `copy_action_accepts_a_selected_dangling_link`.
- Local: `strategy.rs` (as três estratégias locais), `job.rs` (`collect_file_metadata`, `tree_totals`) e `action.rs` (validação das origens e checagem de conflito).
- Reprodução anterior: selecionar um link quebrado junto com outros arquivos. A ação respondia `Source file does not exist`; chamado direto, o job inteiro falhava com `Failed to read metadata`, sem copiar os demais itens. Um link para pasta copiava a pasta inteira, e a movimentação em streaming copiava o alvo e apagava só o link.
- Correção: o link selecionado é o item, como já eram os links dentro de pastas. É recriado com o mesmo alvo, e mover ou renomear age sobre o link.
- Mudança de comportamento: copiar um link para arquivo agora gera um link, não uma cópia do conteúdo. Isso reverte a escolha registrada acima em "Estimativa de progresso da cópia seguia links" ("o caminho selecionado continua sendo seguido"). Windows continua seguindo links.

### Pipe, socket ou dispositivo dentro de uma pasta sumia na movimentação

- Estado: corrigido; `folder_with_a_special_file_is_refused_and_kept`.
- Reprodução anterior: mover em streaming uma pasta com um pipe nomeado. O percurso ignorava o que não fosse arquivo, pasta ou link, a cópia terminava sem erro e o job apagava a pasta de origem com o pipe dentro.
- Correção: a pasta falha com `pipes, sockets and device files are not supported`, antes de copiar conteúdo de arquivo. A origem fica intacta.
- Limite: a cópia (sem mover) da mesma pasta também falha, em vez de pular o item.

### Cópia que falhava na leitura deixava arquivo truncado

- Estado: corrigido junto com a escrita em nome temporário; `copy_that_fails_while_reading_leaves_no_partial_file`.
- Reprodução anterior: copiar `/proc/self/mem`, que abre e falha na primeira leitura, deixava um `mem` vazio no destino.

## URIs de sidecar não reconheciam todos os tipos gerados

- Estado: corrigido localmente; regressão `every_sidecar_kind_and_format_round_trips_through_uri` em `core/tests/addressing_contract_test.rs`.
- Local: `core/src/domain/addressing.rs`, `WingPath::from_uri`.
- Reprodução anterior: gere uma URI de `Thumbstrip` ou `GaussianSplat` com `to_uri` e tente lê-la com `from_uri`. Os diretórios `thumbstrips` e `gaussian_splats` eram recusados com `InvalidSidecarKind`.
- Correção: reconhecer os dois diretórios que os tipos públicos já geram. O teste percorre os sete tipos e os seis formatos, com variante Unicode contendo ponto.
- Limite: valida somente o endereçamento, sem gerar ou resolver arquivos de sidecar.

## JSON de sidecar recusava o próprio formato MessagePack

- Estado: corrigido localmente; regressão `every_sidecar_kind_and_format_round_trips_through_json` em `core/tests/addressing_contract_test.rs`.
- Local: `core/src/ops/sidecar/types.rs`, `SidecarFormat::try_from`, usado pelo desserializador de `WingPath`.
- Reprodução anterior: serialize um `WingPath::Sidecar` com `SidecarFormat::MessagePack` e desserialize o JSON. O valor público `message_pack` falhava com `Invalid sidecar format`.
- Correção: aceitar `message_pack` junto dos aliases existentes `messagepack` e `msgpack`, preservando a representação pública.
- Limite: não altera o formato dos arquivos MessagePack nem os tipos gerados dos clientes.

## Caminhos do provedor genérico de nuvem não faziam ida e volta

- Estado: corrigido localmente; regressão `every_cloud_service_preserves_keys_through_uri_and_json` em `core/tests/addressing_contract_test.rs`.
- Local: `core/src/volume/backend/mod.rs`, `CloudServiceType::from_scheme`.
- Reprodução anterior: construa um `WingPath::cloud` com `CloudServiceType::Other`. Sua URI `cloud://photos/key` retornava `UnknownScheme`, e seu JSON com `service = "cloud"` também era recusado.
- Correção: reconhecer o esquema `cloud` correspondente à variante pública `Other`. O teste verifica os dez provedores, raiz vazia e chaves Unicode com caracteres reservados.
- Limite: nenhum backend de nuvem foi acessado; a correção cobre a identidade dos caminhos.

## Avaliação pública ignorava rejeição por diretórios filhos

- Estado: corrigido localmente; regressão `child_directory_rejection_reaches_the_public_evaluator` em `core/tests/indexing_rules_test.rs`.
- Local: `core/src/ops/indexing/rules.rs`, `IndexerRuler::evaluate_path`.
- Reprodução anterior: configure `RejectIfChildrenDirectoriesArePresent` para `cache`, crie esse subdiretório e avalie a pasta pai. `apply_all` indicava rejeição, mas `evaluate_path` retornava `Accept` porque passava `is_dir = false` à decisão final.
- Correção: usar `metadata.is_dir()` na avaliação. O teste também troca o diretório filho por um arquivo com o mesmo nome e exige aceitação.
- Limite: exercita a API pública das regras; não verifica a reconciliação do watcher nem a remoção de registros já indexados.

## Erro de leitura de diretório aparecia como erro de MessagePack

- Estado: corrigido localmente; regressão `child_rules_distinguish_files_directories_and_missing_paths` em `core/tests/indexing_rules_test.rs`.
- Local: `core/src/ops/indexing/rules.rs`, `accept_dir_for_its_children` e `reject_dir_for_its_children`.
- Reprodução anterior: obtenha metadados de uma pasta e aplique uma regra de diretórios filhos a um caminho inexistente com esses metadados. A falha de `read_dir` virava `RuleParametersRMPDecode(TypeMismatch(...))`, ocultando o erro de filesystem.
- Correção: propagar `Error::Io` com o erro original nas duas regras.
- Limite: o teste usa caminho inexistente; não simula falhas de permissão nem erros durante a iteração de uma pasta já aberta.

## Teste de autostart alterava o XDG global do runner

- Estado: corrigido; o teste existente continua verificando criação, remoção e remoção repetida da entrada.
- Local: `apps/tauri/src-tauri/src/background.rs`, `autostart_file_is_written_and_removed` e `write_autostart`.
- Reprodução anterior: o teste chamava `set_var("XDG_CONFIG_HOME", ...)` no processo compartilhado pelos testes e não restaurava o valor. Outros testes podiam observar o diretório temporário ou um caminho já removido.
- Correção: executar o teste existente num subprocesso com HOME/XDG temporários, sem alterar o ambiente do runner. Separar a gravação da entrada da resolução do ambiente permite que os casos novos verifiquem erros de criação e remoção sem apagar dados existentes.
- Limite: sem sessão gráfica nem execução da entrada de autostart. Não foi observado acesso à configuração real do usuário durante a execução inicial.

## Percentual escapado no Exec descartava os arquivos selecionados

- Estado: corrigido; `escaped_percent_file_codes_remain_literal_and_still_append_files` falhava antes da correção e passou depois. A suíte de `file-opening-linux` terminou com 28 testes unitários e 1 doctest aprovados.
- Local: `apps/tauri/crates/file-opening-linux/src/desktop_entry.rs`, `command_lines`.
- Reprodução anterior: com `Exec=viewer --label=%%f %%u` e os arquivos `/first.txt` e `/second.txt`, a função produzia dois comandos `viewer --label=%f %u`, ambos sem os arquivos. A busca por substring confundia o percentual literal com os códigos `%f` e `%u`.
- Correção: consumir cada par de percentual e código antes de decidir se a entrada aceita um arquivo por comando. Sem código real de arquivo, os dois caminhos são anexados a um único comando. Outro caso verifica que `%%%f` ainda expande o percentual literal seguido do código real.
- Limite: o teste verifica os argumentos gerados, sem executar um aplicativo gráfico ou consultar associações reais do usuário.

## Servidor de mídia respondia 403 para pasta no Windows

- Estado: corrigido; `file_stream_rejects_missing_files_directories_and_relative_paths` falhou no job `Rust Workspace (Windows)` do PR #359 (`403` em vez de `400`) e define o comportamento esperado.
- Local: `apps/tauri/src-tauri/src/server.rs`, `serve_file`.
- Reprodução anterior: pedir uma pasta ao `/file`. No Unix a pasta abre e a checagem `is_dir` responde `400`; no Windows `File::open` falha com acesso negado, que virava `403`.
- Correção: um erro de abertura numa pasta responde `400` nas duas plataformas.
- Limite: conferido só pelo CI do Windows; sem máquina Windows à mão.

## CLI: busca com `--wing-path` inválido pesquisava a biblioteca inteira

- Estado: corrigido; `search_scope_errors_are_rejected_by_the_actual_command_tree` e os testes de `domains/search/args.rs` cobrem endereço inválido e válido.
- Local: `apps/cli/src/domains/search/args.rs`, `FileSearchArgs`.
- Reprodução anterior: `wing search files report --wing-path content://invalid` era aceito. A conversão imprimia um aviso e usava `SearchScope::Library`, ampliando a busca em vez de restringi-la ao caminho pedido.
- Correção: o Clap interpreta o valor com `WingPath::from_uri` e rejeita o endereço que não converte. Um endereço válido continua virando `SearchScope::Path`.

## CLI cria e reconhece incorretamente o serviço systemd

- Estado: reproduzido no Linux com o binário `wing` e um `systemctl` falso. O processo real do usuário não é chamado pelo teste.
- Local: `apps/cli/src/domains/daemon/mod.rs`, instalação e seleção de serviço.
- Reprodução: execute `wing daemon install` com binário em `program files` e data-dir com espaços, aspas, `%` e `$`. A unidade registra `ExecStart` sem aspas. O systemd divide os caminhos e pode expandir os caracteres especiais.
- Causa adicional: a detecção buscava um fragmento em todo o arquivo. Uma unidade para `/data/backup-longer` podia ser usada para `/data/backup`, enquanto a unidade do desktop com argumento protegido passava despercebida.
- Correção: mover a rotina de escape do desktop para `wing-branding` e usar a mesma representação na CLI. Comparar o argumento completo na diretiva `ExecStart` e conferir a instância, aceitando unidades anteriores com caminhos simples.
- Verificação focada: o helper extraído passou casos de aspas e correspondência exata. `systemd-analyze verify` aceitou a unidade com os dois caminhos protegidos. Os testes completos do novo binário estão no lote de validação local.

## CLI: busca aceitava `--wing-path` e `--location` juntos

- Estado: corrigido; a rejeição é verificada no parser de busca e na árvore real de comandos.
- Local: `apps/cli/src/domains/search/args.rs`, `FileSearchArgs`.
- Reprodução anterior: com as duas opções, a conversão usava o caminho e descartava a location sem avisar.
- Correção: `conflicts_with = "location"` faz o parser recusar a combinação e nomear as duas opções.

## CLI: indexação tratava endereço inválido como caminho local

- Estado: corrigido; `malformed_and_nonlocal_addresses_are_rejected_by_all_index_commands` cobre endereço inválido, esquema desconhecido, nuvem e outro dispositivo nos três comandos.
- Local: `apps/cli/src/domains/index/args.rs`, `index start`, `index quick-scan` e `index browse`.
- Reprodução anterior: um valor que falhava em `WingPath::from_uri`, como `content://invalid`, caía em `WingPath::local` e chegava ao core como o caminho literal `content://invalid`.
- Correção: os três comandos usam `local_index_path`, que retorna erro para endereço malformado e para endereço que não é local. Caminhos sem esquema continuam aceitos.

## CLI: checagem de conflito da cópia perdia conflitos reais

- Estado: corrigido; três dos quatro testes de `domains::file::conflict_tests` falhavam antes da correção.
- Local: `apps/cli/src/domains/file/mod.rs`, `check_for_simple_conflicts`.
- Reprodução anterior: com duas origens e conflito só na segunda, a função retornava `false`, pois olhava apenas a primeira. Um link simbólico quebrado no destino também retornava `false`, porque `metadata` segue o link. Com destino em outro dispositivo, um arquivo local de mesmo caminho podia gerar um falso conflito.
- Impacto: o CLI decide por esse resultado se pede confirmação antes de sobrescrever. O efeito no job do daemon não foi testado.
- Correção: verificar todas as origens locais, usar `symlink_metadata` para enxergar o próprio link e ignorar o disco local quando o destino não é deste dispositivo. Erros de acesso diferentes de `NotFound` são propagados.
- Limite: a checagem continua local e sujeita a mudanças no filesystem entre a consulta e a execução do job.

## CLI: Wingdrop enviava caminhos relativos ao daemon

- Estado: corrigido; `wingdrop_relative_path_is_resolved_before_sending` falhava antes da correção.
- Local: `apps/cli/src/domains/network/args.rs`, `From<WingdropSendArgs> for WingdropSendInput`.
- Reprodução anterior: `WingPath::from_uri` aceita um caminho sem esquema como local e o mantinha relativo. O daemon, que tem outro diretório de trabalho, resolveria `relative-file` em outra pasta. Não houve transferência real.
- Correção: o Wingdrop usa o mesmo `local_path` dos comandos de arquivo, que resolve o caminho a partir do diretório do CLI e mantém `local://<dispositivo>/...` como endereço remoto. O teste cobre os dois casos.

## CLI: filtro `--status` de jobs aceitava valor desconhecido

- Estado: corrigido; `job_list_rejects_unknown_status` e `job_monitor_rejects_unknown_status` falhavam antes da correção.
- Local: `apps/cli/src/domains/job/args.rs`, `JobListArgs` e `JobMonitorArgs`.
- Reprodução anterior: `wing job list --status runnnning` passava pelo parser. A conversão para `JobStatus` falhava e virava `None`, o mesmo que listar sem filtro.
- Correção: um `value_parser` recusa o valor e lista os seis status aceitos. Outro teste confirma a conversão dos seis status válidos e a ausência de filtro sem a opção.

## CLI: `job pause`, `resume` e `cancel` saíam com sucesso quando falhavam

- Estado: corrigido; os três testes `failed_*_returns_error` em `apps/cli/src/tests/rpc.rs` falhavam antes da correção.
- Local: `apps/cli/src/domains/job/mod.rs`.
- Reprodução anterior: com resposta `success: false` do daemon, os comandos imprimiam a falha e retornavam `Ok(())`. Scripts recebiam código de saída 0.
- Correção: os três comandos retornam erro quando `success` é falso. No formato JSON a resposta estruturada continua sendo impressa antes do erro.
- Limite: respostas RPC sintéticas em loopback, sem daemon real.

## CLI: `wing logs` ignorava `--data-dir` e `--instance`

- Estado: corrigido; `log_path_uses_the_selected_data_directory` falhava antes da correção.
- Local: `apps/cli/src/domains/logs/mod.rs`, `get_daemon_log_path`, e `apps/cli/src/context.rs`.
- Reprodução anterior: a função usava `wing_core::config::default_data_dir()` e devolvia o log da instalação padrão, mesmo com outro diretório de dados ou outra instância selecionada.
- Correção: `Context` guarda o diretório do daemon (`daemon_data_dir`), já resolvido para a instância nomeada, e a busca de logs parte dele. Os testes usam diretórios temporários e não leem logs reais.
- Limite: o fluxo de streaming (`logs follow`) não foi executado contra um daemon real.

## CLI: `--since` rejeitava o formato mostrado na própria ajuda

- Estado: corrigido; `accepts_documented_naive_timestamp_as_utc` falhava antes da correção.
- Local: `apps/cli/src/domains/sync/mod.rs`, `parse_time_filter`.
- Reprodução anterior: `2025-12-03 10:00:00`, exemplo da ajuda de `wing sync events --since`, retornava erro porque `DateTime::parse_from_str` exige fuso.
- Correção: data sem fuso é lida como UTC, e a ajuda de `sync events` e `sync metrics` diz isso. Datas RFC 3339 mantêm o offset informado.

## CLI: duração extrema em `--since` causava panic

- Estado: corrigido; a regressão foi reproduzida sem daemon.
- Local: `apps/cli/src/domains/sync/mod.rs`, `parse_duration` e `parse_time_filter`.
- Reprodução anterior: `--since '9223372036854775807 weeks ago'` estourava a multiplicação em build de debug.
- Correção: multiplicação, construção da `Duration` e subtração da data usam operações verificadas; valor fora do intervalo vira erro.

## CLI: exportação SQL não escapava apóstrofo no tipo de modelo

- Estado: corrigido; `sql_export_escapes_quotes_in_model_types` falhava antes da correção.
- Local: `apps/cli/src/domains/sync/mod.rs`, `format_events_sql`.
- Reprodução anterior: um modelo chamado `name'with-quote` era interpolado num literal SQL sem duplicar o apóstrofo, gerando SQL inválido.
- Correção: duplicar o apóstrofo, como já era feito para resumo e detalhes. O teste verifica o texto gerado, sem executar SQL.

## CLI: relatório de `index verify` causava panic com caminho Unicode longo

- Estado: corrigido; `index_verify_renders_long_unicode_paths_without_panicking` falhava antes da correção.
- Local: `apps/cli/src/domains/index/mod.rs`, listas de entradas ausentes e obsoletas.
- Reprodução anterior: um caminho com 60 caracteres `é` era cortado num índice de byte fora da fronteira UTF-8.
- Correção: `report_path` abrevia por caracteres. Outro teste cobre o limite de truncamento.

## CLI: `wing status` causava panic com `node_id` Unicode longo

- Estado: corrigido; regressão com resposta RPC sintética.
- Local: `apps/cli/src/main.rs`, tabela de rede do `status`.
- Reprodução anterior: um `node_id` com 26 caracteres `é` era cortado no byte 47, fora da fronteira UTF-8.
- Correção: abreviar por caracteres.
- Limite: não foi demonstrado que um daemon real produza esse identificador.

## CLI: `wing library info <id>` consultava a biblioteca selecionada

- Estado: corrigido; o teste RPC sintético falhava ao comparar o ID enviado.
- Local: `apps/cli/src/domains/library/mod.rs`, `library info`.
- Reprodução anterior: com uma biblioteca selecionada, o comando enviava ao daemon o ID selecionado em vez do informado.
- Correção: usar o ID explícito no contexto da consulta; sem argumento, vale a biblioteca selecionada.

## CLI: monitor de eventos causava panic com ID de job curto

- Estado: corrigido; `short_job_id_is_rendered_without_panicking` falhava antes da correção.
- Local: `apps/cli/src/domains/events/mod.rs`, `summarize_event`, e `apps/cli/src/domains/logs/mod.rs`.
- Reprodução anterior: `&job_id[..8]` causava panic com ID menor que oito bytes ou com caractere multibyte cruzando o oitavo byte.
- Correção: `short_job_id` limita por caracteres. O streaming de logs recebeu o mesmo tratamento, sem teste com stream real.

## CLI: monitor de eventos omitia o campo alterado em `ConfigChanged`

- Estado: corrigido; `config_change_summary_includes_changed_field` falhava antes da correção.
- Local: `apps/cli/src/domains/events/mod.rs`, `summarize_event`.
- Reprodução anterior: um braço anterior do `match` respondia só `Configuration changed` e tornava inalcançável o braço que incluía o nome do campo.
- Correção: remover o braço duplicado.

## Montagem GVFS pode expirar antes de ler o diagnóstico do GIO

- Estado: reproduzido em harness isolado da função `run_mount_command` no Linux.
- Local: `apps/tauri/src-tauri/src/gvfs.rs`.
- Reprodução: use um processo local que escreva 256 KiB no stderr, emita `gio: Permission denied` e saia com código 1. Com prazo de 1 segundo, WingDrive retorna `Timed out connecting`.
- Causa: o processo preenche o pipe enquanto WingDrive aguarda seu término para ler a saída. A montagem pode ocultar o diagnóstico original ou ficar bloqueada até o prazo.
- Correção: executar o GIO com Tokio, consumir stderr enquanto o processo roda, descartar stdout e encerrar o filho se o prazo expirar ou a espera for cancelada.
- Verificação: a suíte instrumentada `WingDrive gvfs::` passou 11 testes. O subprocesso com stderr de 256 KiB devolveu `Permission denied`. Também passaram os casos de senha sintética, processo ausente e prazo excedido. Nenhuma montagem real foi usada.

## Desktop: "Open Library..." tratava a recusa do daemon como sucesso

- Estado: corrigido; `opening_a_library_returns_the_daemon_answer_or_its_error` em `apps/tauri/src-tauri/src/main/tests/events.rs`.
- Local: `apps/tauri/src-tauri/src/main.rs`, item de menu `open-library` (agora `handle_menu_event` e `open_library_request`).
- Reprodução anterior: escolher uma pasta sem biblioteca. O daemon responde `{"Error": {"ValidationError": ...}}`; o handler aceitava qualquer JSON, emitia `library-opened` com o erro e não mostrava o diálogo de falha. Um caminho de seleção que não era local virava `.`, a pasta de trabalho do processo.
- Correção: `open_library_request` devolve o conteúdo de `JsonOk` e transforma `Error` e resposta vazia em mensagem; o menu mostra o diálogo de erro nesses casos e recusa seleção não local. O seletor deixa de abrir na pasta de trabalho do processo.
- Limite: o diálogo nativo não roda no `MockRuntime`; os testes cobrem a requisição e as respostas com um listener TCP.

## Desktop: ID da biblioteca entrava sem escape no script injetado nas janelas

- Estado: corrigido; `injected_globals_are_json_string_literals`.
- Local: `apps/tauri/src-tauri/src/main.rs`, `set_library_id` e `set_current_library_id`.
- Reprodução anterior: um ID com aspas, como `x"; alert(1); "`, fechava o literal de `window.__WINGDRIVE_LIBRARY_ID__` e o resto rodava como script em todas as janelas.
- Correção: `globals_script` escreve a URL e o ID como literais JSON.
- Limite: o ID vem do próprio frontend; não há caminho conhecido para um valor externo chegar aqui.

## Desktop: assinatura padrão do Tauri não recebia ofertas do Wingdrop

- Estado: corrigido; `default_subscription_matches_the_typescript_client` lê `packages/ts-client/src/event-filter.ts` e compara as listas.
- Local: `get_default_event_subscription` em `apps/tauri/src-tauri/src/main.rs`.
- Reprodução anterior: a lista Rust, que diz espelhar `DEFAULT_EVENT_SUBSCRIPTION`, não tinha `WingdropOffered` e `WingdropUpdated`. Uma assinatura sem `eventTypes` não recebia ofertas. Os comentários dos dois lados diziam que `JobProgress` ficava de fora, mas as duas listas o incluem e o gerenciador de jobs o consome.
- Correção: os dois eventos entram na lista Rust e os comentários passam a descrever o que é excluído (`LogMessage`, `IndexingProgress`).
- Limite: o ts-client sempre envia `eventTypes`; o padrão Rust só vale para chamadas sem a lista.

## Desktop: rotas de janela não codificavam IDs vindos do frontend

- Estado: corrigido; `window_routes_encode_identifiers_from_the_frontend` em `apps/tauri/src-tauri/src/windows/tests/mod.rs`.
- Local: `WingDriveWindow::create` em `apps/tauri/src-tauri/src/windows.rs`.
- Reprodução anterior: um `context_id` ou `file_id` com `/` ou `:`, válidos num label de janela, entrava cru na rota (`/media-viewer/x/y`, `/contextmenu?context=a/b:c`) e mudava o caminho lido pelo frontend. A rota do Explorer já codificava; as outras não.
- Correção: settings, inspector, media viewer, quick preview, drag overlay e context menu passam o ID por `percent_encode`.

## Desktop: overlay de voz ficava escondido sem informação de monitor

- Estado: corrigido; `voice_overlay_toggle_closes_an_open_overlay`.
- Local: `WingDriveWindow::VoiceOverlay` em `apps/tauri/src-tauri/src/windows.rs`.
- Reprodução anterior: a janela era criada invisível e, se `position_overlay_window` falhasse (sem monitor atual), o comando retornava erro com a janela já criada. Ela não aparecia, e o próximo atalho só a fechava.
- Correção: a falha de posicionamento vira aviso no log e a janela é mostrada onde o gerenciador de janelas a colocar. `resize_overlay_window` continua retornando o erro.

## Desktop: descoberta mDNS perdia servidores numa rede movimentada

- Estado: corrigido; `browsing_parses_what_avahi_printed_even_when_it_is_stopped` em `apps/tauri/src-tauri/src/network_discovery.rs`.
- Local: `browse_mdns` (agora `browse_with`).
- Reprodução anterior: a função esperava o `avahi-browse` terminar e só depois lia o stdout. Uma listagem maior que o buffer do pipe (64 KiB no Linux) bloqueava o processo, que só parava ao ser morto no limite de tempo; o diálogo esperava o limite inteiro e recebia a listagem truncada. O teste gera 2.000 linhas (~150 KiB).
- Correção: uma thread lê o stdout enquanto o processo roda.
- Limite: verificado com um script no lugar do `avahi-browse`, sem rede mDNS real.

## Seleção da sessão de pareamento pode devolver um código anterior

- Estado: corrigido. Os três testes instrumentados do handler passaram no Linux.
- Local: `PairingProtocolHandler::get_current_pairing_code`, no protocolo de pareamento do core.
- Impacto: com vários códigos de pareamento ativos, o QR pode refletir uma sessão diferente daquela criada mais recentemente. A seleção usava o último elemento da iteração de um `HashMap`.
- Reprodução: insira IDs sequenciais no mesmo algoritmo. Em `coverage/goal/pairing/hash-map-before.log`, o terceiro ID retornou o segundo. A regressão do handler gera vários códigos sem endpoints de rede e verifica atribuição e cancelamento.
- Correção: usar um mapa com ordem de inserção e remover mantendo essa ordem. O código atual passa a acompanhar a última sessão ainda presente no mapa.

## Core: listagem de mídia nunca indicava resultados além do limite

- Estado: corrigido; `media_listing_reports_more_results_than_the_limit` em `core/tests/file_queries_test.rs`.
- Local: `core/src/ops/files/query/media_listing.rs`, `files.media_listing`.
- Reprodução anterior: com `limit: 3` numa pasta com quatro imagens, a consulta usava `LIMIT 3` e depois comparava `total_count > limit` com as mesmas três linhas, então `has_more` era sempre `false`. `total_count` também nunca passava do limite.
- Correção: a consulta busca uma linha além do limite, devolve só as `limit` primeiras e marca `has_more` quando a linha extra existe.
- Limite: a visão de mídia do Explorer pede `limit: 10000` e não lê `has_more`; o efeito visível é uma pasta com mais de 10 mil mídias truncada sem aviso.

## Core: listagem de mídia tratava `_` e `%` no nome da pasta como curinga

- Estado: corrigido; `media_listing_matches_folder_names_literally`.
- Local: `files.media_listing` com `include_descendants: true`.
- Reprodução anterior: em `album_x`, o padrão `LIKE 'album_x/%'` também casava `albumYx/sub/`, e a listagem trazia a mídia da pasta vizinha. O teste falhava com `["inside", "outside"]`.
- Correção: o padrão vem de `directory_subtree_patterns`, que escapa `%`, `_` e `\` e já era usado pela busca e pelo preflight; a consulta declara `ESCAPE '\'`.

## Core: checkpoints de miniaturas perdiam opções e podiam impedir a retomada

- Local: `ThumbnailJob` e `ThumbnailJobConfig` em `core/src/ops/media/thumbnail/job.rs`.
- Reprodução: serialize um job pendente ou em processamento sem local com `rmp_serde::to_vec` e leia com `rmp_serde::from_slice`, como faz a fila de jobs. A leitura falhava com tamanho inválido ou tentava ler o estado de processamento como UUID. Uma seleção de variantes personalizada também era omitida no checkpoint.
- Causa: o MessagePack gravava a estrutura como sequência. Campos opcionais omitidos deslocavam as posições e as variantes tinham `serde(skip)`.
- Correção: gravar posição para local e estado e persistir as variantes. O leitor aceita o formato antigo, recupera progresso e local conforme os campos presentes e usa variantes padrão quando a gravação anterior tiver omitido a seleção. Novos checkpoints preservam a seleção vazia explícita.
- Verificação: a fixture isolada com as estruturas Rust do checkpoint reproduziu a omissão da variante e os erros de leitura. Após a correção, os quatro testes de formato passaram, abrangendo seleção personalizada, vazia e quatro combinações históricas de local e progresso.

## A consulta de jobs perde o motivo de uma falha

- Estado: reproduzido em 2026-11-19, Linux, em `b980cc1fd`.
- Local: `JobExecutor::run`, `JobHandle::wait` e as consultas e monitores de `JobManager`, em `core/src/infra/job/`.
- Reprodução: adicione uma localização dentro do diretório de dados de um daemon descartável. O indexador registra que a pasta de dados não pode ser indexada. Ao consultar jobs com status `Failed`, a mensagem aparece vazia na suíte `own_data_location_test`. A repetição com rede desabilitada reproduziu a falha.
- Causa: o executor publicava `Failed` antes de persistir o erro. As consultas em memória preenchiam `error_message` com `None`, mesmo com o erro disponível no handle. O monitor de eventos buscava a mensagem no banco sujeito à mesma ordem de gravação.
- Impacto: o usuário recebe um job com falha e pode perder a explicação necessária para corrigir a localização. A recusa da pasta de dados continua correta.
- Correção: persistir status, progresso e causa antes de notificar `Failed`. Usar o resultado compartilhado do job para as consultas em memória, para a notificação e para quem espera pelo handle. Consultas de histórico continuam consultando o banco.
- Verificação: 25 testes instrumentados nas suítes de pasta de dados, shutdown de jobs, falhas de cópia, exclusão de location e eventos passaram. A regressão confere a causa em listagem, detalhes e evento, além de verificar que uma pasta vizinha continua indexável.

## Core: resolução de caminho não achava pasta com ponto no nome

- Estado: corrigido; `paths_resolve_through_dotted_folders_and_sibling_locations` em `core/tests/file_queries_test.rs`. Com o resolvedor antigo o teste falha em `dotted folder`.
- Local: `PathResolver::find_entry_by_path` e `resolve_physical_to_entry` em `core/src/ops/indexing/path_resolver.rs`, usados por `files.by_path`, cópia e outras operações.
- Reprodução anterior: cada componente do caminho perdia o trecho após o último ponto antes da busca, porque arquivos guardam nome e extensão separados. Pastas guardam o nome inteiro, então `v1.2` virava `v1` e nada abaixo dela era encontrado. Pela mesma regra, `notes.txt` e a pasta `notes` buscavam o mesmo nome sem olhar a extensão, e o resultado dependia da ordem do banco. Extensões em maiúsculas (`README.MD`) não casavam com a extensão guardada em minúsculas.
- A escolha da location comparava strings: `/shelf` aceitava `/shelf2/other.txt`, procurava o arquivo na location errada e desistia sem testar as demais.
- O dispositivo era procurado pelo slug literal, então o placeholder `local` de `WingPath::local`, usado por clientes sem dispositivo registrado, nunca resolvia. As locations eram alcançadas só pelos volumes do dispositivo, e uma location com `volume_id` nulo (preenchido só no primeiro índice) ficava de fora. Os dois casos foram apontados na revisão do PR.
- Correção: cada componente casa uma entrada com o nome inteiro e sem extensão, ou um arquivo com o radical e a extensão em minúsculas; a location é escolhida por `Path::starts_with`, que compara componentes. `local` e o UUID do dispositivo valem como este dispositivo, e as locations são buscadas por `device_id`.

## Core: watcher descartava arquivos normais em pastas com ponto e sufixo temporário

- Local: `EventFilters::should_skip` em `crates/fs-watcher/src/config.rs`.
- Reprodução: no Linux, abra um diretório dentro de uma pasta cujo nome contém `.tmp`, como a raiz padrão de `tempfile::TempDir`. Após o índice efêmero carregar, crie `document.txt`. A suíte registrou o watch, mas expirou sem receber o arquivo.
- Causa: o filtro buscava `.tmp` e `.temp` em todo o caminho. Qualquer pasta ancestral com esses caracteres descartava os eventos dos descendentes.
- Correção: verificar os sufixos temporários no nome da entrada alterada. Os testes usam diretórios isolados para o daemon, a pasta observada e o destino de restauração.
- Verificação: 31 testes do crate de watcher e uma suíte persistente e outra efêmera passaram instrumentados no Linux. A regressão cobre arquivos normais sob `.tmp` e os quatro sufixos temporários filtrados.

## Core: indexadores concorrentes podem colidir ao gravar o mesmo MIME

- Local: `DatabaseStorage::link_to_content_identity` em `core/src/ops/indexing/database_storage.rs`.
- Reprodução: a suíte persistente do watcher registrou SQLite 2067 em `mime_types.mime_type` enquanto o job de identificação e o watcher processavam arquivos. O log está em `coverage/goal/after-sidecars/persistent-watcher-fixed.log`.
- Causa: a consulta e a criação do MIME são instruções separadas. Dois indexadores podem observar a linha ausente e tentar inseri-la. A segunda operação falha antes de vincular a identidade.
- Correção: inserir com tratamento de conflito na coluna MIME e ler a linha compartilhada. Só quem cria a linha a marca como nova.
- Verificação: dois inserts concorrentes em SQLite retornaram a mesma linha, com um único criador. A suíte persistente instrumentada passou sem colisão de MIME.

## Core: verificação de índice acusava a própria pasta e seus ancestrais

- Estado: corrigido; `a_fresh_index_matches_the_filesystem` em `core/tests/index_verify_test.rs`.
- Local: `IndexVerifyAction::compare_indexes`, ação `indexing.verify`.
- Reprodução anterior: logo depois de indexar uma location, a verificação retornava `is_valid: false` com `/`, `/tmp`, a pasta temporária e a raiz da location como "File exists on filesystem but not in index". O índice efêmero guarda a pasta verificada e cada ancestral até `/`; só a raiz era removida do lado do banco.
- Correção: os dois lados são limitados à pasta verificada e ao que fica abaixo dela. A pasta continua na comparação; a data de modificação dela vem do disco, porque a varredura a registra só como ancestral, sem metadados. O tamanho é comparado só para arquivos: o sistema de arquivos dá 0 para pastas, e a raiz da location guarda o tamanho do conteúdo.

## Core: arquivos por tag falhavam para tag desconhecida só com `include_children`

- Estado: corrigido; `files_by_tag_follow_child_tags_and_confidence`.
- Local: `core/src/ops/tags/files_by_tag.rs`, `tags.files_by_tag`.
- Reprodução anterior: para um UUID sem tag, a consulta devolvia lista vazia com `include_children: false` e o erro `Failed to get descendants: Tag not found` com `true`.
- Correção: tag inexistente devolve lista vazia nos dois casos.

## Core: exclusões e reordenação de Spaces não chegavam aos outros dispositivos

- Estado: corrigido; o caminho local está coberto por `groups_and_items_are_reordered_renamed_and_deleted` em `core/tests/space_layout_test.rs`.
- Local: `spaces.delete`, `spaces.delete_group`, `spaces.delete_item`, `spaces.reorder_groups` e `spaces.reorder_items` em `core/src/ops/spaces/`.
- Reprodução anterior: criar e editar espaços, grupos e itens chamava `library.sync_model`, mas apagar e reordenar não. Os três modelos já aplicam `ChangeType::Delete` recebido; a exclusão local só não era enviada, então o espaço, grupo ou item continuava nos outros dispositivos. A nova ordem também não era enviada, e a reordenação não emitia eventos de recurso para atualizar outras janelas.
- Correção: as três exclusões registram `ChangeType::Delete` antes de apagar a linha, então uma falha no registro não deixa uma exclusão que nenhum dispositivo recebe. A reordenação confere todas as linhas antes, grava a nova ordem numa transação, envia cada linha atualizada e emite os eventos de `space_group` ou `space_item`.
- Limite: o teste lê o log de mudanças que seria enviado (`peer_log`), sem um segundo dispositivo aplicando as mudanças.

## Core: grupos e itens de Space iam para outros dispositivos com o ID local do pai

- Estado: corrigido; `groups_and_items_are_reordered_renamed_and_deleted` lê o `peer_log` e exige `space_uuid` (e `group_uuid` nos itens) em cada inserção e atualização. Com o código anterior, o teste falha em `space_group Insert without space_uuid` com `"space_id":2` no payload. Apontado na revisão do PR.
- Local: `spaces.add_group`, `spaces.add_item`, `spaces.update_group` e a reordenação.
- Reprodução anterior: as ações chamavam `library.sync_model`, que não converte chaves estrangeiras. `space_group` e `space_item` declaram `space_id` e `group_id` em `foreign_key_mappings`, mas o payload saía com os inteiros locais. Quem recebe trata um inteiro sem o campo `_uuid` como já resolvido, então o grupo ou item podia ser gravado sob o espaço ou grupo que tivesse o mesmo número no outro banco.
- Correção: essas ações usam `sync_model_with_db`, que troca os inteiros pelos UUIDs antes do envio.

## Core: item de Space podia ser gravado em grupo de outro espaço

- Estado: corrigido; `groups_and_items_are_reordered_renamed_and_deleted`.
- Local: `spaces.add_item`, `spaces.reorder_groups` e `spaces.reorder_items`.
- Reprodução anterior: `add_item` conferia que o espaço e o grupo existiam, mas não que o grupo pertencia ao espaço; o item ficava com `space_id` de um espaço e `group_id` de outro e aparecia no grupo do segundo. `reorder_groups` aceitava grupos de outro espaço, e `reorder_items` aceitava itens de outro grupo.
- Correção: o grupo precisa pertencer ao espaço informado, e cada item reordenado precisa estar no grupo informado. Sem `group_id`, todos os itens precisam estar no nível do mesmo espaço; a primeira versão desta correção ainda aceitava itens de espaços diferentes, o que a revisão do PR apontou. O erro é o mesmo "not found" de um ID inexistente.

## Core: item fixado no Space resolvia o arquivo errado

- Estado: corrigido; `a_space_layout_lists_groups_items_and_pinned_files`.
- Local: `resolve_wing_path_to_entry_uuid` em `core/src/ops/spaces/add_item/action.rs`.
- Reprodução anterior: o caminho fixado era procurado pelo nome e pela extensão em todo o banco e conferido pelo pai. A pasta `notes` podia resolver para `notes.txt` da mesma pasta, e uma pasta `v1.2` era procurada como arquivo `v1` de extensão `2`, ficando sem arquivo resolvido no layout.
- Correção: o item usa `PathResolver::resolve_to_entry`, o mesmo resolvedor das consultas de arquivo.

## Core: criar uma sincronização de pastas falhava sempre

- Estado: corrigido; `file_sync_test` passou de 1 para 10 casos aprovados, e a migração tem o teste `conduits_reference_entries_and_keep_their_rows`.
- Local: `core/src/infra/db/migration/m20251015_000002_create_sync_tables.rs`, nova `m20261111_000001_fix_sync_conduit_entry_fk.rs`.
- Reprodução anterior: as duas chaves estrangeiras de `sync_conduit` apontavam para a tabela `entry`, que não existe (a tabela é `entries`). O SQLite verifica a tabela pai a cada inserção, então `ConduitManager::create_conduit` falhava com `no such table: main.entry`.
- Correção: a migração original passa a declarar `entries` para bancos novos. A nova migração recria `sync_conduit` e `sync_generation` com as chaves corretas nos bancos existentes, copia as linhas cujas entradas ainda existem e recria os índices, tudo numa transação: uma falha no meio deixa as tabelas originais, e a migração roda de novo na próxima abertura (teste `a_failed_rebuild_keeps_the_original_tables`).
- Limite: o serviço de sincronização de pastas ainda não tem ação nem interface (FSYNC-004 em To Do); o teste `test_mirror_sync_with_files` agora espera o monitor terminar em vez de dormir 100 ms.

## Desktop: arrastar no Linux e no Windows deixava uma sessão de arraste presa

- Estado: corrigido; `drag::tests::begin_drag_off_macos_fails_without_starting_a_session`.
- Local: `begin_drag` em `apps/tauri/src-tauri/src/drag/commands.rs`.
- Reprodução anterior: fora do macOS, o comando registrava a sessão no `DragCoordinator` e emitia `drag:began` para todas as janelas antes de responder que o arraste só existe no macOS. O círculo da visão de tamanhos (`SizeCircle.tsx`) chama `platform.startDrag` em qualquer plataforma.
- Impacto: as janelas recebiam o início de um arraste que nunca acontecia e nunca recebiam `drag:ended`. Por 30 segundos, até a sessão ser considerada antiga, cada nova tentativa falhava com "A drag operation is already in progress".
- Correção: fora do macOS o comando responde com o erro sem registrar sessão nem emitir eventos.

## Desktop: o frontend não conseguia encerrar nem reconhecer o fim de um arraste

- Estado: corrigido; `drag::tests::frontend_drag_config_and_results_keep_their_wire_format` e os testes de `drag:ended`.
- Local: `DragResult` em `apps/tauri/src-tauri/src/drag/events.rs`.
- Reprodução anterior: `#[serde(tag = "type", rename_all = "camelCase")]` gravava as variantes como `dropped`, `cancelled` e `failed`. O frontend envia `{ type: "Cancelled" }` em `useDragOperation.ts` e compara `event.result.type === "Dropped"` em `useDropZone.ts`. O comando `end_drag` recusava o argumento com "unknown variant `Cancelled`".
- Impacto: no macOS, cancelar pelo frontend não encerrava a sessão, que bloqueava novos arrastes por 30 segundos, e `useDropZone` nunca reconhecia um `drag:ended` como soltura.
- Correção: o enum mantém os nomes das variantes em Pascal case, como o tipo TypeScript declara. Os campos (`operation`, `target`, `error`) não mudam.

## Desktop: serviço systemd do daemon quebrava caminhos com espaço

- Estado: corrigido em 2026-11-12; `command_tests::service::systemd::unit_arguments_survive_spaces_and_systemd_specifiers` e `installing_writes_the_unit_then_reloads_enables_and_starts_it`.
- Local: `apps/tauri/src-tauri/src/main.rs`, `install_daemon_service` (ramo Linux), agora `systemd_unit` e `systemd_exec_argument`.
- Reprodução anterior: com `WINGDRIVE_DATA_DIR=/home/eu/Meus Arquivos`, o comando "instalar como serviço" gravava `ExecStart=/caminho/wing-daemon --data-dir /home/eu/Meus Arquivos`. O systemd separa argumentos sem aspas nos espaços e expande `%` e `$` dentro deles, então o daemon recebia `--data-dir /home/eu/Meus` e um argumento solto `Arquivos`. Um `%` ou `$` no caminho também mudava o valor.
- Impacto: o serviço iniciava o daemon na pasta errada ou falhava na leitura dos argumentos, e o app esperava 3 s antes de mostrar "Daemon failed to start after installing service". Identificado pela especificação de linha de comando do `systemd.service`; não foi reproduzido contra um gerenciador systemd real, porque os testes não alcançam o systemd do usuário.
- Correção: cada argumento de `ExecStart` vai entre aspas duplas, com `\` e `"` escapados, `%` como `%%`, `$` como `$$` e quebra de linha como `\n`.
- Limite: o serviço continua usando a pasta da instância como `--data-dir` e não passa `--instance`, então instalar o serviço a partir de uma instância nomeada inicia o daemon padrão na porta 6969. Não foi alterado aqui.

## CLI: fixture de systemd falhava ao executar a cópia do binário

- Local: `apps/cli/tests/daemon_service_test.rs`.
- Reprodução: execute o binário instrumentado com `--test-threads=4`. A coleta falhou no teste de daemon ausente. O segundo replay falhou no teste de ativação com `ETXTBSY` (erro 26).
- Causa: o erro persistiu com inodes separados e apenas um Cargo ativo. A execução concorrente da fixture permite que um processo recém-criado herde temporariamente o descritor gravável da cópia que outra fixture está preparando.
- Correção: serializar a preparação e a execução dessas fixtures num mesmo processo. Cada cenário continua isolado em diretório temporário.
- Verificação: os quatro testes instrumentados passaram. Trinta replays com quatro threads concluíram 120 testes sem falhas.

## Prompts do CLI repetem indefinidamente com stdin fechado

- Estado: reproduzido no SHA `423a8686d`.
- Local: `apps/cli/src/util/confirm.rs`, nas funções `prompt_for_choice`, `prompt_for_list` e `prompt_for_text`.
- Reprodução: execute cada prompt com stdin redirecionado de `/dev/null`. Um harness isolado das funções originais atingiu o limite de 200 ms nos três casos e saiu com código 124 do `timeout`.
- Causa: `read_line` retorna zero bytes ao final da entrada. Os loops tratavam EOF como resposta inválida e repetiam a leitura e a impressão.
- Impacto: uma cópia com conflito usa o primeiro prompt e pode ficar presa quando stdin fecha durante o uso em scripts.
- Correção: encerrar ao receber EOF, rejeitar listas vazias e manter o índice escolhido mesmo quando os rótulos se repetem. Respostas inválidas com entrada aberta continuam permitindo nova tentativa.
- Verificação: os três processos passaram a sair com código 1 e `Aborted by user: end of input`. Cinco testes das funções passaram em um harness Rust isolado, incluindo erro de leitura e resposta em branco. O harness usa o contrato mínimo de `ConfirmationRequest` e cobre os prompts de stdin/stdout, sem terminal interativo.

## A CLI não desativa o agendamento de sincronização na nuvem

- Estado: reproduzido em 2026-11-19, Linux, em `b980cc1fd`.
- Local: `apps/cli/src/domains/integrations/mod.rs`, `cloud_sync`, e `core/src/ops/cloud_sync/ops.rs`, `CloudSyncUpdateInput` e `CloudSyncUpdateAction::execute`.
- Reprodução: execute `wing integrations cloud-sync update <id> --every 0` para um par com agendamento. O teste de contrato capturou `interval_minutes: null`. O handler RPC preservou o intervalo com `null` e antes da correção rejeitou zero com `Use at least 5 minutes between runs`.
- Impacto: o comando termina com sucesso e a sincronização automática continua quando o usuário pediu execução manual.
- Causa: `Some(None)` e `None` produzem o mesmo JSON. A desserialização perdia a distinção entre limpar o intervalo e preservar o valor.
- Correção: o protocolo de atualização interpreta zero como limpar o agendamento, conserva o intervalo com campo ausente ou `null` e mantém a validação dos intervalos positivos. A CLI transmite o zero explícito.
- Verificação: 562 testes da CLI e os 6 testes do contrato RPC passaram instrumentados no Linux, sem ignorados nem avisos do compilador. O teste com SQLite descartável verifica a atualização positiva, a rejeição de 1 minuto, a preservação em `null` e a limpeza em zero. O teste de loopback verifica o zero enviado pela CLI.

## Desktop: a listagem de volumes do GIO escondia falhas

- Local: `list_mountable_volumes` em `apps/tauri/src-tauri/src/gvfs.rs` e `NetworkSection.tsx`.
- Reprodução: no Linux, substitua o subprocesso por uma fixture que emita `gio: volume monitor unavailable` no stderr e termine com código 1. A chamada retornava `Ok([])` e a barra lateral ficava vazia.
- Causa: a listagem avaliava o stdout sem conferir o código de saída.
- Correção: retornar o diagnóstico do GIO em caso de falha e oferecer nova tentativa na barra lateral. Uma listagem vazia bem-sucedida continua válida.
- Verificação: a regressão falhou com `unwrap_err()` sobre `Ok([])` antes da correção. Depois, 12 testes instrumentados de GVFS e um teste React passaram. Os testes também cobrem erro sem stderr, executável ausente e recuperação após nova tentativa. Usam subprocessos descartáveis e uma plataforma de teste.

## Desktop: inicialização GTK registrava avisos de aceleradores descartados

- Local: `setup_menu` e `setup_menus` em `apps/tauri/src-tauri/src/main.rs`.
- Reprodução: inicie e encerre o desktop Linux sob Xvfb e D-Bus privados. O pacote AUR emitiu dez avisos `no accelerator ... installed`. O binário instrumentado do checkout emitiu onze.
- Causa: o startup instalava o menu completo e substituía seu menu efetivo por um vazio no Linux e no Windows.
- Correção: instalar diretamente o menu vazio nesses dois sistemas. Os itens usados pelo IPC de seleção continuam acessíveis no estado.
- Verificação: oito testes de menu passaram. O binário instrumentado abriu a janela, respondeu ao Ping do daemon e encerrou com status zero. O replay teve zero avisos de aceleradores GTK.

## Desktop: a listagem de origem mantinha o arquivo depois de uma movimentação

- Reprodução: abra as duas pastas com listagens normalizadas e mova um arquivo entre elas por fora do app. A pasta de destino recebe o arquivo, mas a origem mantém a linha antiga. A suíte de ponte reproduziu também o caso de 20 arquivos.
- Causa: o evento de recurso continha apenas os caminhos atuais. O daemon filtrava a assinatura da pasta de origem antes que o cliente pudesse remover do cache o item fora de escopo.
- Correção: incluir o caminho anterior nos metadados de roteamento do evento, mantendo o recurso com seu caminho atual.
- Diagnóstico da fixture: quatro cenários falhavam primeiro por interceptar o método privado de assinatura com a assinatura antiga. Remover a interceptação recuperou exclusão e renomeação e isolou as duas falhas de movimentação.
- Verificação: passaram os seis testes da ponte de cache e os 15 testes vizinhos de busca,
  eventos efêmeros e filtros. A suíte usa o daemon real, Bun e diretórios temporários.

## Core: raízes de busca sobrepostas inflavam o resultado de duplicatas

- Local: `DuplicateDetectionJob::collect_files` em `core/src/ops/files/duplicate_detection/job.rs`.
- Reprodução: buscar duas cópias de 2.048 bytes selecionando a pasta pai, uma subpasta, um arquivo e um caminho equivalente com `..`. Com um terceiro arquivo do mesmo tamanho e conteúdo diferente, o modo hash retornava dois grupos, seis duplicatas e 12.288 bytes.
- Causa: cada raiz percorria novamente os caminhos que outra raiz já havia visitado.
- Correção: resolver cada raiz uma vez e compartilhar os caminhos visitados. Links simbólicos continuam fora do conjunto, e o caminho apresentado mantém a primeira seleção.
- Verificação: a regressão instrumentada confirmou um grupo e 2.048 bytes recuperáveis nos modos hash, verificação completa e nome/tamanho. O modo só por tamanho retorna os três arquivos distintos. O primeiro build do teste exigiu explicitar o tipo coletado após E0283.

## Core: reutilização de inode quebrava a promoção de um arquivo no watcher

- Evidência: em `Rust Workspace` do PR #474, `test_location_watcher` recebeu o Create de `promoted.txt`. O indexador tentou mover a raiz `watched` para o arquivo e SQLite rejeitou a mudança com `UNIQUE constraint failed` na tabela de fechamento.
- Causa: o fallback por inode aceitava entradas de outro tipo, incluindo a raiz e caminhos ainda existentes. O pareamento de Remove/Create também podia tratar o inode reciclado de um diretório como o mesmo arquivo.
- Correção: só inferir mudança por inode dentro da localização para entradas do mesmo tipo com origem ausente. Ao parear remoções, comparar o tipo registrado e verificar tamanho e mtime de arquivos.
- Regressão: o cenário de mover `node_modules/promoted.txt` para a raiz continua exigindo a entrada no banco. As histórias vizinhas exercitam renomeação, exclusão e reutilização de inode.
## Core: remover uma localização retornava antes de o indexador parar

- Evidência: em `Rust Workspace` dos PRs #468 e #470, `removing_a_location_cancels_its_jobs` falhou com `cancelled job still reports Running`. As mensagens de arquivos ausentes e a queda do canal do task vieram depois do encerramento da fixture.
- Causa: o gerenciador esperava 100 ms após o pedido em vez de aguardar o resultado da tarefa. O worker podia perder o cancelamento entre a leitura do sinal de cancelado e a publicação de que a tarefa estava rodando. A descoberta paralela também podia deixar subtarefas no runtime ao interromper o job.
- Correção: coordenar a transição do worker com a sinalização de cancelamento, encerrar os workers da descoberta antes de devolver o erro de interrupção e aguardar o término real antes de apagar o registro do job.
- Regressão: o teste exige a transição para `Cancelled` antes de remover a localização e verificar o banco.

## Two-host fetch, 2026-12-20

- FSYNC-007. Rename an indexed file while both peers are online. The source retained its entry UUID but the other catalog still used the previous name after a later insert arrived. Publish the committed watcher move through the same update path as file edits.
- FSYNC-007. Kill the sender after the first 4 MiB of a verified 256 MiB pull. The receiver discarded the partial but reported the job as completed. A verified copy with failures and no successful files must fail.

## CLI integration tests picked a stale daemon, 2026-12-21

On Arch Linux with a separate Cargo build directory, daemon_bin in
apps/cli/tests/cli_daemon.rs found an old executable in the compiler
cache before checking the directory of the tested CLI. Three of eight
daemon tests failed with "No volume found for location path". The
isolated daemon logged "df command failed". Changing the temporary
directory and waiting for discovery did not help. Setting WING_DAEMON_BIN
to the current build made the same mirror test pass. Prefer the sibling
of CARGO_BIN_EXE_wing after the explicit override. The eight daemon and
15 process tests then passed without the override.
