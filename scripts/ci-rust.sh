#!/usr/bin/env bash
# Runs the Rust CI gates for a scope printed by scripts/ci-scope.sh.
#
# CI and scripts/ci-local.sh both call this, so the two cannot drift. A full scope
# lints the workspace and runs every Rust test CI runs. An app scope such as
# `desktop` lints only that app's crates and runs only its tests, which skips the
# test build of wing-core (about 7 minutes on a hosted runner).
#
# Usage: scripts/ci-rust.sh full | lint | verify | tests | <area>...   (areas: desktop server cli mobile)
#
# `tests` runs only the test part of `full`; scripts/coverage-rust.sh uses it so
# coverage measures the same tests CI runs.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

step() {
	if [ -n "${GITHUB_ACTIONS:-}" ]; then
		if [ -n "${in_group:-}" ]; then echo "::endgroup::"; fi
		echo "::group::$*"
		in_group=1
	else
		printf '\n==> %s\n' "$*"
	fi
}

[ "$#" -gt 0 ] || { echo "usage: $0 full | <area>..." >&2; exit 2; }

# The tests of each platform's file-opening backend compile only on that platform.
case "$(uname -s)" in
	MINGW* | MSYS* | CYGWIN*) file_opening_crate=file-opening-windows ;;
	*) file_opening_crate=file-opening-linux ;;
esac

# Tauri's build script and rust-embed need these directories to exist.
mkdir -p apps/tauri/dist apps/web/dist

# Keeping wing-core out of the desktop shell halves its dependency graph, which
# keeps `tauri dev` and the release bundle fast.
check_desktop_shell_deps() {
	step "Desktop shell does not depend on wing-core"
	local tree
	tree=$(cargo tree --locked -p wingdrive -e normal,build --prefix none)
	if grep -q '^wing-core ' <<< "$tree"; then
		echo "error: apps/tauri/src-tauri depends on wing-core. Move what it needs into a crate under crates/." >&2
		cargo tree --locked -p wingdrive -e normal,build -i wing-core >&2
		exit 1
	fi
}

# Core integration suites. The contract suites check pure functions, so they run on every
# platform. The filesystem suites open a library, index or watch real folders, archive or
# move files. They are validated on Linux only, so they stay off the Windows required check
# until a Windows run proves them.
core_contract_tests=(
	addressing_contract_test
	wing_contract_test
	tag_validation_contract_test
)
core_filesystem_tests=()
if [ "$(uname -s)" = Linux ]; then
	core_filesystem_tests=(
		archive_contract_test
		aggregate_sizes_watcher_test
		google_drive_picker_test
		microsoft_integration_test
		uuid_reconciliation_test
		volume_offline_test
		tag_manager_contract_test
		indexing_rules_test
		rpc_validation_contract_test
		preflight_test
		search_test
		directory_listing_first_response_test
		ephemeral_coverage_test
		thumbnail_generation_test
		copy_action_test
		duplicate_detection_test
		location_export_import_test
		event_filtering_test
		job_registration_test
		sync_event_log_test
		tag_integration_test
		tagging_persistence_test
		move_streaming_test
		file_move_test
		entry_move_integrity_test
		location_remove_jobs_test
		nested_locations_test
		# Mounts ext4 images on loop devices, with sudo when the runner is not root.
		location_unmount_test
		copy_symlink_test
		copy_conflict_test
		delete_strategy_test
		copy_failure_test
		cloud_copy_test
		unfinished_copy_test
		# Mounts images of disks that ignore case, with sudo when the runner is not root.
		folder_copy_test
		file_ops_safety_test
		path_diff_test
		file_undo_test
		app_config_action_test
		indexing_test
		fs_watcher_test
		ephemeral_watcher_test
		library_test
		file_queries_test
		google_integration_test
		index_verify_test
		wing_layout_test
		file_sync_test
		file_sync_simple_test
		file_sync_mirror_e2e_test
		sync_backfill_race_test
		sync_catch_up_test
		sync_full_state_test
		folder_rename_test
		copy_progress_test
		config_persistence_test
		database_migration_test
		event_system_test
		job_shutdown_test
		sidecar_lifecycle_test
		sidecar_address_contract_test
		sidecar_generation_test
		sidecar_kill_test
		ephemeral_bridge_test
		typescript_bridge_test
		typescript_search_bridge_test
		own_data_location_test
		normalized_cache_fixtures_test
		content_change_test
		indexing_responder_reindex_test
		reused_inode_test
		indexing_database_reconciliation_test
		proxy_pairing_protocol_test
		analyze_events
		files_rpc_e2e_test
		library_lifecycle_rpc_test
		library_encryption_test
		library_sharing_test
		public_share_test
		library_lock_test
		library_restore_test
		library_ops_rpc_test
		source_search_test
		source_related_test
		file_structure_test
		resource_events_test
		live_update_routing_test
		shared_device_slug_test
		phase_snapshot_test
		job_lifecycle_test
		job_resumption_integration_test
		job_manager_test
		job_transitions_test
		library_manager_test
		daemon_rpc_test
		daemon_instances_test
		sync_resilience_test
		sync_peer_test
		volume_detection_test
		volume_fingerprint_stability_test
		volume_tracking_test
		storage_class_test
		# Mounts ext4 images on loop devices, with sudo when the runner is not root.
		volume_class_test
		redundancy_test
		# Also mounts ext4 images, and kills a real wing-daemon at each step of a copy.
		redundancy_protect_test
		volume_tracking_with_test_volumes
		wasm_bridge_test
		wasm_extension_test
		wasm_job_execution_test
		relay_pairing_test
		tags_rpc_e2e_test
		volume_rpc_e2e_test
		sync_rpc_e2e_test
		network_rpc_test
		peer_frame_limits_test
		volume_cloud_add_test
		files_cloud_delete_test
		metadata_manager_test
		# Each of these spawns its own test binary once per device (Alice, Bob, Carol)
		# and pairs them over loopback with real networking.
		device_pairing_test
		device_persistence_test
		proxy_pairing_test
		relay_only_pairing_test
		cross_device_copy_test
		file_copy_pull_test
		file_transfer_test
		file_transfer_with_restart_test
		sync_setup_test
		transitive_sync_backfill_test
		library_access_entries_test
		library_access_test
	)
fi

# Suites whose cases run one at a time. Some share watcher and indexer timing. In the others each
# case starts its own Core, which sets the process-wide current device ID; in parallel, one case
# could resolve "local" paths against another case's device and find nothing.
# One name per line, so that parallel branches do not conflict.
core_serial_tests=(
	cloud_copy_test
	content_change_test
	copy_failure_test
	directory_listing_first_response_test
	file_move_test
	file_queries_test
	file_undo_test
	files_cloud_delete_test
	files_rpc_e2e_test
	folder_copy_test
	google_integration_test
	indexing_database_reconciliation_test
	indexing_test
	job_transitions_test
	library_access_entries_test
	library_encryption_test
	library_lifecycle_rpc_test
	library_lock_test
	library_manager_test
	library_ops_rpc_test
	library_restore_test
	library_sharing_test
	library_test
	live_update_routing_test
	location_unmount_test
	metadata_manager_test
	microsoft_integration_test
	nested_locations_test
	network_rpc_test
	peer_frame_limits_test
	public_share_test
	redundancy_protect_test
	redundancy_test
	reused_inode_test
	shared_device_slug_test
	sidecar_address_contract_test
	sidecar_generation_test
	source_related_test
	source_search_test
	storage_class_test
	sync_backfill_race_test
	sync_catch_up_test
	sync_full_state_test
	typescript_bridge_test
	unfinished_copy_test
	volume_class_test
	volume_cloud_add_test
	wasm_bridge_test
	wasm_extension_test
	wasm_job_execution_test
)

# Every test command below builds the same packages, so Cargo resolves one feature set
# and compiles each dependency once. Narrowing `-p` to one package resolves different
# features for shared crates (wing-core gains `cli` from wing-cli; tokio, windows-sys and
# others differ), and Cargo rebuilds them and everything above them: on a cold Windows
# runner that cost about 35 minutes per extra package set.
test_packages=(-p wing-core -p wing-cli -p wing-bench -p wingdrive)
cargo_test() {
	cargo test --locked "${test_packages[@]}" "$@"
}

# Core unit tests that run on Windows and macOS. Every core unit test passed on Linux; other
# platforms keep the modules already proven there until a run shows the rest pass too.
# `recipe::` is wing-bench's only test module, which shares the `--lib` run.
non_linux_lib_tests=(
	crypto::key_manager::tests
	ops::files::query::file_checksum
	ops::files::query::vcs_status
	ops::files::query::templates
	ops::files::create_entry
	ops::files::copy::landing
	ops::files::copy::cloud::tests::a_download_keeps
	volume::backend::cloud::tests::a_joined_path_finds_the_file
	domain::content_identity::tests
	library::lock::tests
	# Replaces a file that was open a moment before, which each platform does in its own way.
	infra::job::logger::tests
	# One disk has one name on every system. The answers of each are recorded in the tests.
	volume::physical_disk::tests
	volume::platform::macos_disk::tests
	volume::platform::windows_disk::tests
	volume::classification::tests
	volume::medium::tests
	library::folder::tests
	library::manager::
	recipe::
)

run_full_tests() {
	# One build of every test binary, so the runs below only execute them. Building
	# wing-core's integration tests also builds its binaries (wing-daemon and the type
	# generators) with the same features.
	step "Build test binaries"
	local core_test_flags=()
	for test in "${core_contract_tests[@]}" ${core_filesystem_tests[@]+"${core_filesystem_tests[@]}"}; do
		core_test_flags+=(--test "$test")
	done
	local cli_test_flags=()
	if [ "$(uname -s)" = Linux ]; then
		# cli_daemon starts the wing-daemon built above with the core tests.
		cli_test_flags+=(--test daemon_service_test --test cli_process --test cli_daemon)
	fi
	local build_args=(--no-run --lib --bin WingDrive --bin wing
		"${cli_test_flags[@]}" "${core_test_flags[@]}"
		--test branding_legacy_paths --test sync_metrics_test --test sync_realtime_test
		--test sync_backfill_test --test sync_absent_device_test
		--test sync_nested_locations_test)
	local artifacts=""
	if [ "${WING_PARALLEL_TESTS:-0}" = 1 ] && [ "$(uname -s)" = Linux ]; then
		artifacts=$(mktemp)
		cargo_test "${build_args[@]}" --message-format=json-render-diagnostics > "$artifacts"
	else
		cargo_test "${build_args[@]}"
	fi
	# Small crates with their own dependency trees; building them apart costs seconds.
	cargo test --locked --no-run -p wing-branding -p wing-daemon-address
	cargo test --locked --no-run -p "$file_opening_crate"
	cargo test --locked --no-run -p file-clipboard-windows

	# ADAPT-003: the contract harness that the templates, the registry checks and
	# `wing adapter test` run. Its fixture adapter is a Python script.
	if [ "$(uname -s)" = Linux ]; then
		step "Test the adapter contract harness"
		cargo test --locked -p wing-archive --lib --test harness_test --test source_search_test
		# ADAPT-031 and ADAPT-033: the screening of every model, the upgrade of a 3.20.0 library,
		# and imports that are killed.
		cargo test --locked -p wing-archive --test source_screening_test --test upgrade_test \
			--test import_test
		# The adapter contract with its sandbox, which needs bubblewrap, and the adapter store.
		cargo test --locked -p wing-archive --test script_adapter_test --test store_test
	fi

	# ADAPT-027: an adapter update that adds a search field rebuilds the search index.
	# ADAPT-028: the records related to one, their bounds and who may read them; deleting a source
	# never touches another folder.
	step "Test adapter source search migrations, related records and deletion"
	cargo test --locked -p wing-archive --test search_migration_test --test related_records_test \
		--test delete_source_test

	step "Test branding, daemon addresses, key storage and legacy path resolution"
	cargo test --locked -p wing-branding -p wing-daemon-address
	cargo_test --test branding_legacy_paths

	step "Test core and developer tool units"
	if [ "$(uname -s)" = Linux ]; then
		cargo_test --lib
		# Pause, resume and cancel of tasks, which every job goes through.
		cargo test --locked -p wing-task-system --test integration_test
	else
		cargo_test --lib -- "${non_linux_lib_tests[@]}"
	fi

	step "Test core contracts"
	for test in "${core_contract_tests[@]}"; do
		cargo_test --test "$test"
	done

	if [ "${#core_filesystem_tests[@]}" -gt 0 ]; then
		step "Test core libraries, indexing and file operations on a real filesystem"
		local suites=()
		for test in "${core_filesystem_tests[@]}"; do
			case " ${core_serial_tests[*]} " in
				*" $test "*)
					if [ -n "$artifacts" ]; then
						suites+=("$test:serial")
					else
						cargo_test --test "$test" -- --test-threads=1
					fi ;;
				*)
					if [ -n "$artifacts" ]; then
						suites+=("$test")
					else
						cargo_test --test "$test"
					fi ;;
			esac
		done
		if [ -n "$artifacts" ]; then
			python3 scripts/ci-suites.py "$artifacts" "${suites[@]}"
			rm -f "$artifacts"
		fi
	fi

	step "Test CLI contracts and configuration"
	cargo_test --bin wing
	if [ "$(uname -s)" = Linux ]; then
		cargo_test --test daemon_service_test
		step "Test the CLI binary against an isolated daemon"
		cargo_test --test cli_process --test cli_daemon
	fi

	step "Test desktop IPC and launch handling"
	cargo_test --bin WingDrive
	cargo test --locked -p "$file_opening_crate"
	cargo test --locked -p file-clipboard-windows

	step "Test two-device sync"
	cargo_test \
		--test sync_metrics_test \
		--test sync_realtime_test \
		--test sync_backfill_test \
		--test sync_absent_device_test \
		--test sync_nested_locations_test
}

# The TypeScript client is generated from Rust types; a stale copy compiles but sends or
# reads the wrong shapes at runtime. It runs the generator the test build already linked,
# so it adds no build of its own. The types do not depend on the platform, so Windows and
# macOS skip it.
check_generated_types() {
	[ "$(uname -s)" = Linux ] || return 0
	step "Generated TypeScript types are current"
	"${CARGO_TARGET_DIR:-target}/debug/generate_typescript_types"
	if ! git diff --exit-code -- packages/ts-client/src/generated; then
		echo "error: packages/ts-client/src/generated is out of date. Run 'cargo run --bin generate_typescript_types' and commit the result." >&2
		exit 1
	fi
}

if [ "$1" = "tests" ]; then
	run_full_tests
elif [ "$1" = "full" ] || [ "$1" = "lint" ] || [ "$1" = "verify" ]; then
	if [ "$1" != verify ]; then
		check_desktop_shell_deps
		step "clippy (workspace)"
		cargo clippy --workspace --locked -- -D warnings
	fi
	if [ "$1" != lint ]; then
		run_full_tests
		check_generated_types
	fi
else
	packages=()
	for area in "$@"; do
		read -r -a flags <<< "$(scripts/ci-scope.sh --packages "$area")"
		packages+=("${flags[@]}")
	done

	step "clippy ($*)"
	cargo clippy --locked "${packages[@]}" -- -D warnings

	if [[ " $* " == *" desktop "* ]]; then
		check_desktop_shell_deps

		step "Test desktop IPC and launch handling"
		cargo build --locked --bin wing-daemon
		cargo test --locked -p wingdrive --bin WingDrive
		cargo test --locked -p "$file_opening_crate"
		cargo test --locked -p file-clipboard-windows
	fi

	if [[ " $* " == *" cli "* ]]; then
		step "Test CLI contracts and configuration"
		cargo test --locked -p wing-cli --bin wing
		if [ "$(uname -s)" = Linux ]; then
			cargo test --locked -p wing-cli --test daemon_service_test
		fi
	fi
fi

if [ -n "${in_group:-}" ]; then echo "::endgroup::"; fi
printf '\nRust gates passed (%s)\n' "$*"
