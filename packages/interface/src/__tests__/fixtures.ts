/** Typed fixtures for the entities most components read. Override only what a test is about. */
import type {Device, Library, Location, Volume} from '@wingdrive/ts-client';

export function deviceFixture(overrides: Partial<Device> = {}): Device {
	return {
		id: 'device-laptop',
		name: 'Work laptop',
		slug: 'laptop',
		os: 'Linux',
		os_version: '6.12',
		hardware_model: 'ThinkPad T14',
		cpu_model: 'Ryzen 7',
		cpu_architecture: 'x86_64',
		cpu_cores_physical: 8,
		cpu_cores_logical: 16,
		cpu_frequency_mhz: 3200,
		memory_total_bytes: 32 * 1024 ** 3,
		form_factor: 'Laptop',
		manufacturer: 'Lenovo',
		gpu_models: ['Radeon 680M'],
		boot_disk_type: 'SSD',
		boot_disk_capacity_bytes: 1024 ** 4,
		swap_total_bytes: 0,
		network_addresses: ['192.168.1.20'],
		capabilities: {},
		is_online: true,
		last_seen_at: '2026-03-01T12:00:00Z',
		sync_enabled: true,
		created_at: '2026-01-01T00:00:00Z',
		updated_at: '2026-03-01T12:00:00Z',
		is_current: true,
		is_paired: false,
		is_connected: false,
		connection_method: null,
		...overrides
	} as Device;
}

export function volumeFixture(overrides: Partial<Volume> = {}): Volume {
	return {
		id: 'volume-root',
		fingerprint: 'fp-root',
		device_id: 'device-laptop',
		name: 'System',
		library_id: 'library-1',
		is_tracked: true,
		mount_point: '/',
		mount_points: ['/'],
		volume_type: 'Primary',
		mount_type: 'System',
		disk_type: 'SSD',
		file_system: 'Btrfs',
		total_capacity: 1000 * 1024 ** 3,
		available_space: 250 * 1024 ** 3,
		is_read_only: false,
		hardware_id: null,
		cloud_identifier: null,
		cloud_config: null,
		apfs_container: null,
		container_volume_id: null,
		path_mappings: [],
		is_user_visible: true,
		auto_track_eligible: true,
		read_speed_mbps: null,
		write_speed_mbps: null,
		created_at: '2026-01-01T00:00:00Z',
		updated_at: '2026-03-01T12:00:00Z',
		last_seen_at: '2026-03-01T12:00:00Z',
		total_files: 120000,
		total_directories: 9000,
		last_stats_update: null,
		display_name: null,
		is_favorite: false,
		color: null,
		icon: null,
		error_message: null,
		is_mounted: true,
		...overrides
	} as Volume;
}

export function libraryFixture(statistics: Partial<Library['statistics']> = {}): Library {
	return {
		id: 'library-1',
		name: 'Home',
		description: null,
		path: '/home/user/.wingdrive/libraries/Home.winglibrary',
		created_at: '2026-01-01T00:00:00Z',
		updated_at: '2026-03-01T12:00:00Z',
		settings: {} as Library['settings'],
		statistics: {
			total_files: 120000,
			total_size: 400 * 1024 ** 3,
			location_count: 2,
			tag_count: 7,
			device_count: 1,
			unique_content_count: 100000,
			total_capacity: 1000 * 1024 ** 3,
			available_capacity: 250 * 1024 ** 3,
			thumbnail_count: 5000,
			database_size: 64 * 1024 ** 2,
			sidecar_count: 5000,
			sidecar_size: 512 * 1024 ** 2,
			browsed_file_count: 0,
			last_indexed: '2026-03-01T11:00:00Z',
			updated_at: '2026-03-01T12:00:00Z',
			...statistics
		}
	};
}

export function locationFixture(overrides: Partial<Location> = {}): Location {
	return {
		id: 'location-documents',
		library_id: 'library-1',
		wing_path: {Physical: {device_slug: 'laptop', path: '/home/user/Documents'}},
		name: 'Documents',
		index_mode: 'Deep',
		scan_interval: null,
		total_size: 12 * 1024 ** 3,
		file_count: 4200,
		directory_count: 310,
		scan_state: 'Idle',
		created_at: '2026-01-01T00:00:00Z',
		updated_at: '2026-03-01T12:00:00Z',
		last_scan_at: '2026-03-01T11:00:00Z',
		is_available: true,
		ignore_patterns: [],
		...overrides
	} as Location;
}
