import {
	Channel,
	invoke,
	convertFileSrc as tauriConvertFileSrc
} from '@tauri-apps/api/core';
import {listen} from '@tauri-apps/api/event';
import {homeDir} from '@tauri-apps/api/path';
import {getCurrentWebviewWindow} from '@tauri-apps/api/webviewWindow';
import {ask, open, save} from '@tauri-apps/plugin-dialog';
import {open as shellOpen} from '@tauri-apps/plugin-shell';
import {i18n} from '@wingdrive/interface';
import type {
	AdminOperation,
	AdminRunOutcome,
	ContextAction,
	AvailableUpdate,
	DesktopSettings,
	UpdateProgress,
	UpdaterInfo,
	DiscoveredServer,
	FileChooserPortalStatus,
	FilePickerRequest,
	FilePickerSelection,
	MountableVolume,
	NetworkMount,
	OpenRequest,
	Platform,
	TerminalSession,
	TerminalSessionOptions
} from '@wingdrive/interface';
import {
	beginDrag,
	onDragBegan,
	onDragEnded,
	onDragEntered,
	onDragLeft,
	onDragMoved
} from './lib/drag';

let _isDragging = false;

/**
 * Tauri platform implementation
 */
export const platform: Platform = {
	platform: 'tauri',
	nearby: {
		networks: () => invoke('nearby_networks'),
		start: (bind, invite, title, update) => {
			const events = new Channel<string[]>();
			events.onmessage = update;
			return invoke<void>('nearby_start', {bind, invite, title, events});
		},
		answer: (answer) => invoke('nearby_answer', {answer}),
		copy: (text) => invoke('plugin:clipboard-manager|write_text', {text})
	},
	resolveSymlink: (path) =>
		invoke<[string, boolean]>('resolve_symlink', {path}),
	...(navigator.platform.startsWith('Linux')
		? {
				listNetworkMounts: () => invoke<NetworkMount[]>('list_network_mounts'),
				listMountableVolumes: () =>
					invoke<MountableVolume[]>('list_mountable_volumes'),
				discoverNetworkServers: () =>
					invoke<DiscoveredServer[]>('discover_network_servers'),
				mountNetworkLocation: (uri: string, password?: string) =>
					invoke<NetworkMount>('mount_network_location', {
						uri,
						password: password || null
					}),
				unmountNetworkLocation: (path: string) =>
					invoke<void>('unmount_network_location', {path}),
				getFilePickerRequest: () =>
					invoke<FilePickerRequest | null>('file_chooser_request'),
				respondFilePicker: (selection: FilePickerSelection) =>
					invoke<void>('file_chooser_respond', {selection}),
				cancelFilePicker: () => invoke<void>('file_chooser_cancel'),
				getFileChooserPortal: () =>
					invoke<FileChooserPortalStatus>('file_chooser_portal_status'),
				setFileChooserPortal: (enabled: boolean) =>
					invoke<FileChooserPortalStatus>('file_chooser_portal_set', {enabled}),
			}
		: {}),
	...(navigator.platform.startsWith('Linux') || navigator.platform.startsWith('Win')
		? {
				startFileDrag: (paths: string[]) =>
					invoke<void>('start_file_drag', {paths}),
				runAsAdmin: async (operation: AdminOperation) =>
					await invoke<AdminRunOutcome>('run_as_admin', {operation})
			}
		: {}),
	...(navigator.platform.startsWith('Linux') || navigator.platform.startsWith('Win')
		? {
				writeFileClipboard: (paths: string[], cut: boolean) =>
					invoke<void>('write_file_clipboard', {paths, cut}),
				readFileClipboard: () =>
					invoke<[string[], boolean]>('read_file_clipboard')
			}
		: {}),

	async openDirectoryPickerDialog(opts) {
		const result = await open({
			directory: true,
			multiple: opts?.multiple ?? false,
			title: opts?.title ?? i18n.t('common:platform.chooseFolder'),
			defaultPath: opts?.defaultPath
		});

		return result;
	},

	async openFilePickerDialog(opts) {
		const result = await open({
			directory: false,
			multiple: opts?.multiple ?? false,
			title: opts?.title ?? i18n.t('common:platform.chooseFile')
		});

		return result;
	},

	async saveFilePickerDialog(opts) {
		const result = await save({
			title: opts?.title ?? i18n.t('common:platform.saveFile'),
			defaultPath: opts?.defaultPath
		});

		return result;
	},

	async saveTextFile(suggestedName, text, title) {
		return invoke<boolean>('save_text_file', {suggestedName, text, title});
	},

	openLink(url: string) {
		shellOpen(url);
	},

	confirm(message: string, callback: (result: boolean) => void) {
		// window.confirm() is broken on WebView2 (Windows): returns true without showing a dialog.
		// Use Tauri's native dialog plugin on Windows. macOS/Linux webviews handle it fine.
		// TODO: Consider using ask() on all platforms for consistent native UX.
		if (navigator.platform.startsWith('Win')) {
			void ask(message, {title: 'WingDrive', kind: 'warning'}).then(
				(result) => {
					callback(result);
				},
				() => {
					callback(false);
				}
			);
		} else {
			callback(window.confirm(message));
		}
	},

	convertFileSrc(filePath: string) {
		return tauriConvertFileSrc(filePath);
	},

	async getMediaSrc(filePath: string) {
		return invoke<string>('get_file_stream_url', {path: filePath});
	},

	async revealFile(filePath: string) {
		await invoke('reveal_file', {path: filePath});
	},

	async onExternalFileDrop(callback) {
		const currentWindow = getCurrentWebviewWindow();
		return await currentWindow.onDragDropEvent((event) => {
			switch (event.payload.type) {
				case 'enter':
					callback({type: 'enter', paths: event.payload.paths});
					break;
				case 'drop':
					callback({type: 'drop', paths: event.payload.paths});
					break;
				case 'leave':
					callback({type: 'leave'});
					break;
				default:
					callback({type: 'over'});
			}
		});
	},

	async shareFiles(filePaths: string[]) {
		await invoke('share_files', {paths: filePaths});
	},

	async getAppsForPaths(paths: string[]) {
		return await invoke<Array<{id: string; name: string; icon?: string; is_default?: boolean}>>(
			'get_apps_for_paths',
			{paths}
		);
	},

	homeDir,

	async openTerminal(path: string) {
		await invoke('open_terminal', {path});
	},

	async setDefaultAppForPath(path: string, appId: string) {
		await invoke('set_default_app_for_path', {path, appId});
	},

	async getContextActions(paths: string[]) {
		return invoke<ContextAction[]>('get_context_actions', {paths});
	},

	async runContextAction(id: string, paths: string[]) {
		await invoke('run_context_action', {id, paths});
	},

	async openTerminalSession({
		cwd,
		cols,
		rows,
		onOutput,
		onFolderChange,
		onExit
	}: TerminalSessionOptions): Promise<TerminalSession> {
		// Raw channel messages arrive as an ArrayBuffer.
		const output = new Channel<ArrayBuffer>();
		output.onmessage = (data) => onOutput(new Uint8Array(data));
		const folder = new Channel<string>();
		folder.onmessage = (path) => onFolderChange?.(path);
		const exit = new Channel<number | null>();
		exit.onmessage = (code) => onExit(code);
		const {id, hostname} = await invoke<{id: number; hostname: string | null}>('terminal_open', {
			cwd,
			size: {cols, rows},
			output,
			folder,
			exit
		});

		// One write in flight keeps keystrokes in order; what arrives meanwhile goes out together.
		let pending = '';
		let writing = false;
		const flush = async () => {
			writing = true;
			while (pending) {
				const data = pending;
				pending = '';
				try {
					await invoke('terminal_write', {id, data});
				} catch {
					pending = '';
				}
			}
			writing = false;
		};

		return {
			hostname,
			write(data) {
				pending += data;
				if (!writing) void flush();
			},
			resize: (cols, rows) => invoke('terminal_resize', {id, size: {cols, rows}}),
			follow: (path) => invoke<boolean>('terminal_follow', {id, path}),
			close: () => invoke('terminal_close', {id})
		};
	},

	async openPathDefault(path: string) {
		return await invoke<
			| {status: 'success'}
			| {status: 'file_not_found'; path: string}
			| {status: 'app_not_found'; app_id: string}
			| {status: 'permission_denied'; path: string}
			| {status: 'platform_error'; message: string}
		>('open_path_default', {path});
	},

	async openPathWithApp(path: string, appId: string) {
		return await invoke<
			| {status: 'success'}
			| {status: 'file_not_found'; path: string}
			| {status: 'app_not_found'; app_id: string}
			| {status: 'permission_denied'; path: string}
			| {status: 'platform_error'; message: string}
		>('open_path_with_app', {path, appId});
	},

	async openPathsWithApp(paths: string[], appId: string) {
		return await invoke<
			Array<
				| {status: 'success'}
				| {status: 'file_not_found'; path: string}
				| {status: 'app_not_found'; app_id: string}
				| {status: 'permission_denied'; path: string}
				| {status: 'platform_error'; message: string}
			>
		>('open_paths_with_app', {paths, appId});
	},

	async getSidecarPath(
		libraryId: string,
		contentUuid: string,
		kind: string,
		variant: string,
		format: string
	) {
		return await invoke<string>('get_sidecar_path', {
			libraryId,
			contentUuid,
			kind,
			variant,
			format
		});
	},

	async updateMenuItems(items) {
		await invoke('update_menu_items', {items});
	},

	async getCurrentLibraryId() {
		try {
			return await invoke<string>('get_current_library_id');
		} catch {
			return null;
		}
	},

	async setCurrentLibraryId(libraryId: string) {
		await invoke('set_current_library_id', {libraryId});
	},

	async onLibraryIdChanged(callback: (libraryId: string) => void) {
		const unlisten = await listen<string>('library-changed', (event) => {
			callback(event.payload);
		});
		return unlisten;
	},

	async showDesktopNotification(request) {
		await invoke('show_desktop_notification', {request});
	},

	async setTrayUpdates(label) {
		await invoke('set_tray_updates', {label});
	},

	appearanceSync: (action, profile, title) => invoke('appearance_sync', {action, profile, title}),
	syncAppearance: (publish,title) => invoke<{theme:string;language:string}|null>("sync_appearance",{publish,title}),
	async getDesktopSettings() {
		return await invoke<DesktopSettings>('get_desktop_settings');
	},

	async setDesktopSettings(settings: DesktopSettings) {
		return await invoke<DesktopSettings>('set_desktop_settings', {settings});
	},

	async getUpdaterInfo() {
		return await invoke<UpdaterInfo>('updater_info');
	},

	async checkForUpdate() {
		return await invoke<AvailableUpdate | null>('check_for_update');
	},

	async installUpdate(onProgress?: (progress: UpdateProgress) => void) {
		const unlisten = onProgress
			? await listen<UpdateProgress>('updater://progress', (event) => onProgress(event.payload))
			: undefined;
		try {
			await invoke('install_update');
		} finally {
			unlisten?.();
		}
	},

	async takeOpenRequests() {
		return await invoke<OpenRequest[]>('take_open_requests');
	},

	async onOpenRequests(callback: () => void) {
		return await listen('open-requests', () => callback());
	},

	async showWindow(window: any) {
		await invoke('show_window', {window});
	},

	async closeWindow(label: string) {
		await invoke('close_window', {label});
	},

	async toggleVoiceOverlay() {
		await invoke('toggle_voice_overlay');
	},

	async onWindowEvent(event: string, callback: () => void) {
		const unlisten = await listen(event, () => {
			callback();
		});
		return unlisten;
	},

	dropTargetWritable: (path) => invoke<boolean>('drop_target_writable', {path}),
	closeExplorers: () => invoke<void>('close_explorers'),
	getCurrentWindowLabel() {
		const window = getCurrentWebviewWindow();
		return window.label;
	},

	closeCurrentWindow: () => invoke<void>('close_focused_explorer'),

	async getSelectedFileIds() {
		return await invoke<string[]>('get_selected_file_ids');
	},

	async setSelectedFileIds(fileIds: string[]) {
		await invoke('set_selected_file_ids', {fileIds});
	},

	async onSelectedFilesChanged(callback: (fileIds: string[]) => void) {
		const unlisten = await listen<string[]>(
			'selected-files-changed',
			(event) => {
				callback(event.payload);
			}
		);
		return unlisten;
	},

	async getAppVersion() {
		const {getVersion} = await import('@tauri-apps/api/app');
		return await getVersion();
	},

	async getDaemonStatus() {
		return await invoke<{
			is_running: boolean;
			socket_path: string;
			server_url: string | null;
			server_token?: string | null;
			started_by_us: boolean;
			exit_code?: number | null;
			logs_folder?: string;
		}>('get_daemon_status');
	},

	async openDaemonLogsFolder() {
		await invoke('open_daemon_logs_folder');
	},

	async startDaemonProcess() {
		await invoke('start_daemon_process');
	},

	async stopDaemonProcess() {
		await invoke('stop_daemon_process');
	},

	async onDaemonConnected(callback: () => void) {
		const unlisten = await listen('daemon-connected', () => {
			callback();
		});
		return unlisten;
	},

	async onDaemonDisconnected(callback: () => void) {
		const unlisten = await listen('daemon-disconnected', () => {
			callback();
		});
		return unlisten;
	},

	async onDaemonStarting(callback: () => void) {
		const unlisten = await listen('daemon-starting', () => {
			callback();
		});
		return unlisten;
	},

	async checkDaemonInstalled() {
		return await invoke<boolean>('check_daemon_installed');
	},

	async installDaemonService() {
		await invoke('install_daemon_service');
	},

	async uninstallDaemonService() {
		await invoke('uninstall_daemon_service');
	},

	async openMacOSSettings() {
		await invoke('open_macos_settings');
	},

	async applyMacOSStyling() {
		await invoke('apply_macos_styling');
	},

	async resizeWindow(label: string, width: number, height: number) {
		await invoke('resize_overlay_window', {label, width, height});
	},

	async startDrag(config) {
		const currentWindow = getCurrentWebviewWindow();
		const sessionId = await beginDrag(
			{
				items: config.items.map((item) => ({
					id: item.id,
					kind: item.kind
				})),
				overlayUrl: '/drag-overlay',
				overlaySize: [200, 150],
				allowedOperations: config.allowedOperations
			},
			currentWindow.label
		);
		_isDragging = true;
		return sessionId;
	},

	async onDragEvent(event, callback) {
		const handlers: Record<
			string,
			(handler: (payload: any) => void) => Promise<() => void>
		> = {
			began: onDragBegan,
			moved: onDragMoved,
			entered: onDragEntered,
			left: onDragLeft,
			ended: onDragEnded
		};
		const handler = handlers[event];
		if (!handler) {
			throw new Error(`Unknown drag event: ${event}`);
		}
		const unlisten = await handler((payload: any) => {
			if (event === 'ended') {
				_isDragging = false;
			}
			callback(payload);
		});
		return unlisten;
	},

	isDragging() {
		return _isDragging;
	},

	async registerKeybind(id, accelerator, handler) {
		// Use the global handler if available (initialized in keybinds.ts)
		const global = window.__WINGDRIVE__;
		if (global?.registerKeybind) {
			await global.registerKeybind(id, accelerator, handler);
		}
	},

	async unregisterKeybind(id) {
		// Use the global handler if available (initialized in keybinds.ts)
		const global = window.__WINGDRIVE__;
		if (global?.unregisterKeybind) {
			await global.unregisterKeybind(id);
		}
	}
};
