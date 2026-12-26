import type {Appearance} from '../theme/portable';
import {ControlLabels} from '@wingdrive/primitives';
import {useTranslation} from '../i18n';
import type {DesktopNotificationRequest} from '../components/JobManager/jobNotification';
import {createContext, PropsWithChildren, useContext} from 'react';

/** Files dragged from the operating system into a window (Tauri only) */
export type ExternalFileDropEvent =
	| {type: 'enter'; paths: string[]}
	| {type: 'over'}
	| {type: 'drop'; paths: string[]}
	| {type: 'leave'};

/**
 * Platform abstraction layer
 *
 * This allows the interface to remain platform-agnostic while providing
 * platform-specific functionality like file pickers, native commands, etc.
 */
export type AppearanceStatus = 'off' | 'pending' | 'active' | 'conflict' | 'unavailable';

export type Platform = {
	/** Platform discriminator */
	platform: 'web' | 'tauri';

	/** The desktop owns the file dialog and the one-time CLI session. */
	nearby?: {
		networks(): Promise<[address: string, name: string][]>;
		start(bind: string, invite: string | null, title: string, update: (fields: string[]) => void): Promise<void>;
		answer(value: string): Promise<void>;
		copy(text: string): Promise<void>;
	};

	/** Open native directory picker dialog (Tauri only) */
	openDirectoryPickerDialog?(opts?: {
		title?: string;
		multiple?: boolean;
		/** Folder the picker opens in. */
		defaultPath?: string;
	}): Promise<string | string[] | null>;

	/** Open native file picker dialog (Tauri only) */
	openFilePickerDialog?(opts?: {
		title?: string;
		multiple?: boolean;
	}): Promise<string | string[] | null>;

	/** Save file picker dialog (Tauri only) */
	saveFilePickerDialog?(opts?: {
		title?: string;
		defaultPath?: string;
	}): Promise<string | null>;

	/** Ask where to save a small text file and write it (desktop). False when the person cancels. */
	saveTextFile?(suggestedName: string, text: string, title: string): Promise<boolean>;

	/** Open a URL in the default browser */
	openLink(url: string): void;

	/** Show native confirmation dialog */
	confirm(message: string, callback: (result: boolean) => void): void;

	/** Convert a file path to a URL that can be loaded in the webview */
	convertFileSrc?(filePath: string): string;

	/**
	 * URL for streaming a media file with range support.
	 *
	 * Video and audio need this instead of `convertFileSrc`: on Linux playback
	 * runs through GStreamer, which fetches the URL itself and cannot resolve
	 * the webview's asset protocol.
	 */
	getMediaSrc?(filePath: string): Promise<string>;

	/** Reveal a file in the native file manager (Finder on macOS, Explorer on Windows, etc.) */
	revealFile?(filePath: string): Promise<void>;

	/** Subscribe to files dragged from the operating system into this window (Tauri only) */
	onExternalFileDrop?(
		callback: (event: ExternalFileDropEvent) => void
	): Promise<() => void>;

	/** Share files using native system share sheet (macOS/iOS only) */
	shareFiles?(filePaths: string[]): Promise<void>;

	/** Get applications that can open the given file paths (intersection for multiple files) */
	getAppsForPaths?(paths: string[]): Promise<OpenWithApp[]>;

	/** Open file with system default application */
	openPathDefault?(path: string): Promise<OpenResult>;

	/** Network locations and devices mounted through gvfs (Tauri/Linux only) */
	listNetworkMounts?(): Promise<NetworkMount[]>;

	/** Phones, cameras and other devices gvfs can mount (Tauri/Linux only) */
	listMountableVolumes?(): Promise<MountableVolume[]>;

	/** File servers on the local network and SSH hosts (Tauri/Linux only) */
	discoverNetworkServers?(): Promise<DiscoveredServer[]>;

	/** Mount a URI such as sftp://user@host/ (Tauri/Linux only) */
	mountNetworkLocation?(uri: string, password?: string): Promise<NetworkMount>;

	/** Unmount a gvfs location by its folder (Tauri/Linux only) */
	unmountNetworkLocation?(path: string): Promise<void>;

	/** Open the user's terminal in a folder */
	openTerminal?(path: string): Promise<void>;

	/** Run the user's shell in a folder for the terminal docked under the Explorer (Tauri only) */
	openTerminalSession?(options: TerminalSessionOptions): Promise<TerminalSession>;

	/** The user's home folder on this device (Tauri only) */
	homeDir?(): Promise<string>;

	/** Make an application the default for this file's type */
	setDefaultAppForPath?(path: string, appId: string): Promise<void>;
	/** User-defined context menu actions (Dolphin service menus) for these local paths */
	getContextActions?(paths: string[]): Promise<ContextAction[]>;
	/** Run a context menu action from `getContextActions` on these local paths */
	runContextAction?(id: string, paths: string[]): Promise<void>;
	/** Repeat a file operation with administrator rights (Linux polkit, Windows UAC) */
	runAsAdmin?(operation: AdminOperation): Promise<AdminRunOutcome>;
	resolveSymlink?(path: string): Promise<[string, boolean]>;
	writeFileClipboard?(paths: string[], cut: boolean): Promise<void>;
	/** Hand absolute local paths to an OS drag that other apps can drop (Linux) */
	startFileDrag?(paths: string[]): Promise<void>;
	readFileClipboard?(): Promise<[string[], boolean]>;

	/** Show a native desktop notification carrying WingDrive's name and logo */
	showDesktopNotification?(request: DesktopNotificationRequest): Promise<void>;

	/** Show a tray menu entry with this label (pending updates), or remove it with null */
	setTrayUpdates?(label: string | null): Promise<void>;

	/** Open file with specific application */
	openPathWithApp?(path: string, appId: string): Promise<OpenResult>;

	/** Open multiple files with specific application */
	openPathsWithApp?(paths: string[], appId: string): Promise<OpenResult[]>;

	/** Get the physical path to a sidecar file */
	getSidecarPath?(
		libraryId: string,
		contentUuid: string,
		kind: string,
		variant: string,
		format: string
	): Promise<string>;

	/** Update native menu item states (Tauri only) */
	updateMenuItems?(items: MenuItemState[]): Promise<void>;

	/** Get the current library ID from platform state (Tauri global state) */
	getCurrentLibraryId?(): Promise<string | null>;

	/** Set the current library ID in platform state and sync to all windows (Tauri only) */
	setCurrentLibraryId?(libraryId: string): Promise<void>;

	/** Listen for library ID changes across all windows (Tauri only) */
	onLibraryIdChanged?(
		callback: (libraryId: string) => void
	): Promise<() => void>;

	/** Show a specific window type (Tauri only) */
	showWindow?(window: any): Promise<void>;

	/** Close a window by label (Tauri only) */
	closeWindow?(label: string): Promise<void>;

	/** Toggle the floating voice overlay window */
	toggleVoiceOverlay?(): Promise<void>;

	/** Listen for window events (Tauri only) */
	onWindowEvent?(event: string, callback: () => void): Promise<() => void>;

	syncAppearance?(publish: Appearance | null, title: string): Promise<Appearance | null>;
	appearanceSync?(
		action: 'enable' | 'disable' | 'status' | 'tick',
		profile?: Appearance,
		title?: string
	): Promise<{status: AppearanceStatus; profile: Appearance | null}>;

	/** Read desktop shell settings: tray background mode and start at login (Tauri only) */
	getDesktopSettings?(): Promise<DesktopSettings>;

	/** Save desktop shell settings and apply the login autostart entry (Tauri only) */
	setDesktopSettings?(settings: DesktopSettings): Promise<DesktopSettings>;

	/** Who installs updates of this copy and its version (Tauri only) */
	getUpdaterInfo?(): Promise<UpdaterInfo>;

	/** Look for a newer signed release; null means up to date (Tauri only) */
	checkForUpdate?(): Promise<AvailableUpdate | null>;

	/** Download, verify and install the newest release, then restart (Tauri only) */
	installUpdate?(onProgress?: (progress: UpdateProgress) => void): Promise<void>;

	/** Take folders queued by launchers, `xdg-open` or other apps (Tauri only) */
	takeOpenRequests?(): Promise<OpenRequest[]>;

	/** Listen for newly queued open requests (Tauri only) */
	onOpenRequests?(callback: () => void): Promise<() => void>;

	/** Get current window label (Tauri only) */
	getCurrentWindowLabel?(): string;
	dropTargetWritable?(path: string): Promise<boolean>;
	closeExplorers?(): Promise<void>;

	/** The file chooser request this window answers, or null when it ended (Linux Tauri only) */
	getFilePickerRequest?(): Promise<FilePickerRequest | null>;

	/** Return the user's choice to the app that asked; rejects with a FilePickerError (Linux Tauri only) */
	respondFilePicker?(selection: FilePickerSelection): Promise<void>;

	/** Cancel this window's file chooser request and close the window (Linux Tauri only) */
	cancelFilePicker?(): Promise<void>;

	/** State of the WingDrive file chooser switch in the portal configuration (Linux Tauri only) */
	getFileChooserPortal?(): Promise<FileChooserPortalStatus>;

	/** Turn the WingDrive file chooser on or off for apps that use the portal (Linux Tauri only) */
	setFileChooserPortal?(enabled: boolean): Promise<FileChooserPortalStatus>;

	/** Close current window (Tauri only) */
	closeCurrentWindow?(): Promise<void>;

	/** Get currently selected file IDs from platform state (Tauri only) */
	getSelectedFileIds?(): Promise<string[]>;

	/** Set selected file IDs in platform state and sync to all windows (Tauri only) */
	setSelectedFileIds?(fileIds: string[]): Promise<void>;

	/** Listen for selected file changes across all windows (Tauri only) */
	onSelectedFilesChanged?(
		callback: (fileIds: string[]) => void
	): Promise<() => void>;

	/** Get app version (Tauri only) */
	getAppVersion?(): Promise<string>;

	/** Get daemon status (Tauri only) */
	getDaemonStatus?(): Promise<{
		is_running: boolean;
		socket_path: string;
		server_url: string | null;
		server_token?: string | null;
		started_by_us: boolean;
		/** Exit code of a daemon the app started that has already stopped */
		exit_code?: number | null;
		/** Signal that ended that daemon, which then has no exit code (Linux and macOS) */
		exit_signal?: number | null;
		/** Folder holding the daemon's log files */
		logs_folder?: string;
	}>;

	/** Open the daemon's log folder in the system file manager (Tauri only) */
	openDaemonLogsFolder?(): Promise<void>;

	/** Start daemon process (Tauri only) */
	startDaemonProcess?(): Promise<void>;

	/** Stop daemon process (Tauri only) */
	stopDaemonProcess?(): Promise<void>;

	/** Listen for daemon connection events (Tauri only) */
	onDaemonConnected?(callback: () => void): Promise<() => void>;

	/** Listen for daemon disconnection events (Tauri only) */
	onDaemonDisconnected?(callback: () => void): Promise<() => void>;

	/** Listen for daemon starting events (Tauri only) */
	onDaemonStarting?(callback: () => void): Promise<() => void>;

	/** Check if daemon is installed as a service (Tauri only) */
	checkDaemonInstalled?(): Promise<boolean>;

	/** Install daemon as a service (Tauri only) */
	installDaemonService?(): Promise<void>;

	/** Uninstall daemon service (Tauri only) */
	uninstallDaemonService?(): Promise<void>;

	/** Open macOS system settings (Tauri/macOS only) */
	openMacOSSettings?(): Promise<void>;

	/** Apply macOS titlebar styling (Tauri/macOS only) */
	applyMacOSStyling?(): Promise<void>;

	/** Resize a named window and let the host reposition it if needed */
	resizeWindow?(label: string, width: number, height: number): Promise<void>;

	// Drag and Drop API (Tauri only)

	/** Start a native drag operation */
	startDrag?(config: {
		items: Array<{
			id: string;
			kind:
				{type: 'file'; path: string} | {type: 'text'; content: string};
		}>;
		allowedOperations: Array<'copy' | 'move' | 'link'>;
	}): Promise<string>;

	/** Listen for drag events */
	onDragEvent?(
		event: 'began' | 'moved' | 'entered' | 'left' | 'ended',
		callback: (payload: any) => void
	): Promise<() => void>;

	/** Check if a drag operation is in progress */
	isDragging?(): boolean;

	// Keybind API

	/** Register a keybind handler (Tauri only) */
	registerKeybind?(
		id: string,
		accelerator: string,
		handler: () => void | Promise<void>
	): Promise<void>;

	/** Unregister a keybind handler (Tauri only) */
	unregisterKeybind?(id: string): Promise<void>;
};

/** A mounted network location or device, browsed through its folder */
export interface NetworkMount {
	name: string;
	path: string;
	kind: string;
}

/** A device that can be mounted, such as a phone */
export interface MountableVolume {
	name: string;
	uri: string;
}

/** A file server announced on the network or named in ~/.ssh/config */
export interface DiscoveredServer {
	/** Readable name, such as `homesystem (SFTP)` */
	name: string;
	/** Address to mount, such as `sftp://homesystem/` */
	uri: string;
	/** URI scheme: `sftp`, `smb`, `ftp`, `dav`, `davs` or `nfs` */
	kind: string;
	/** `mdns` or `ssh-config` */
	source: string;
}

/** How the desktop app behaves when its window closes and at login */
export interface DesktopSettings {
	keep_in_background: boolean;
	start_at_login: boolean;
	/** A login start stays in the tray instead of showing the window */
	start_minimized: boolean;
	/** Look for a new signed release after startup (AppImage and Windows) */
	check_for_updates: boolean;
	/** Terminal command for Open Terminal Here; null detects one */
	terminal_command: string | null;
}

/**
 * Who installs new versions: WingDrive itself (AppImage, Windows), the system
 * package manager (pacman, yay, apt), or nobody yet (macOS)
 */
export type UpdateChannel = 'self_update' | 'package_manager' | 'unsupported';

export interface UpdaterInfo {
	channel: UpdateChannel;
	current_version: string;
}

export interface AvailableUpdate {
	version: string;
	date: string | null;
	notes: string | null;
}

export interface UpdateProgress {
	downloaded: number;
	total: number | null;
}

/** Which portal method opened a file picker window */
export type FilePickerMode = 'open' | 'save' | 'save_files';

/** A filter rule as the requesting app sent it */
export type FilePickerRule =
	| {kind: 'glob'; pattern: string}
	| {kind: 'mime_type'; pattern: string};

export interface FilePickerFilter {
	name: string;
	rules: FilePickerRule[];
	/** Globs for every rule; MIME types already resolved */
	globs: string[];
}

export interface FilePickerChoice {
	id: string;
	label: string;
	/** Empty for a check box, whose values are "true" and "false" */
	options: {id: string; label: string}[];
	initial: string;
}

export interface FilePickerOptions {
	accept_label: string | null;
	modal: boolean;
	multiple: boolean;
	directory: boolean;
	filters: FilePickerFilter[];
	current_filter: number | null;
	choices: FilePickerChoice[];
	current_folder: string | null;
	current_name: string | null;
	current_file: string | null;
	files: string[];
}

/** A portal file chooser request waiting in a picker window */
export interface FilePickerRequest {
	id: string;
	mode: FilePickerMode;
	app_id: string;
	parent_window: string;
	title: string;
	options: FilePickerOptions;
	start_folder: string;
	suggested_name: string | null;
}

/** What the picker returns; paths are local and absolute */
export type FilePickerSelection =
	| {
			kind: 'open';
			paths: string[];
			choices: [string, string][];
			current_filter: number | null;
	  }
	| {
			kind: 'save';
			path: string;
			overwrite: boolean;
			choices: [string, string][];
			current_filter: number | null;
	  }
	| {kind: 'save_files'; folder: string; choices: [string, string][]};

/** Why a selection was refused; `exists` asks before replacing a file */
export type FilePickerError =
	| {kind: 'exists'; path: string}
	| {kind: 'invalid'; reason: string};

export interface FileChooserPortalStatus {
	enabled: boolean;
	/** The portals.conf file the switch edits */
	config_file: string;
	/** Its current FileChooser value */
	value: string | null;
	/** Whether wingdrive.portal is installed where xdg-desktop-portal looks */
	backend_installed: boolean;
}

/** A folder the desktop asked WingDrive to open, with an optional entry to select */
export interface OpenRequest {
	directory: string;
	select: string | null;
}

/** Application that can open a file */
export interface TerminalSessionOptions {
	/** Absolute local folder the shell starts in */
	cwd: string;
	cols: number;
	rows: number;
	/** Bytes the shell printed; a UTF-8 character can span two calls */
	onOutput(data: Uint8Array): void;
	/** The shell changed its folder on its own, for example after `cd` */
	onFolderChange?(path: string): void;
	/** The shell ended, with its exit code when known */
	onExit(code: number | null): void;
}

/** A shell running on a pseudo-terminal */
export interface TerminalSession {
	/** This machine's name, which shells put in the folders they report with OSC 7 */
	hostname: string | null;
	/** Send keystrokes or pasted text, delivered in call order */
	write(data: string): void;
	resize(cols: number, rows: number): Promise<void>;
	/** Change the shell to `path`, now or once a running program ends; false when it cannot go there */
	follow(path: string): Promise<boolean>;
	/** Hang up the shell */
	close(): Promise<void>;
}

/** A file operation to repeat with administrator rights; paths are absolute local paths */
export type AdminOperation =
	| {type: 'delete'; paths: string[]}
	| {type: 'rename'; path: string; new_name: string}
	| {type: 'create_folder'; parent: string; name: string}
	| {type: 'transfer'; sources: string[]; destination: string; move_files: boolean};

/** One file or folder that an administrator retry could not change */
export interface AdminItemFailure {
	path: string;
	error: string;
}

/** Result of repeating an operation with administrator rights */
export type AdminRunOutcome =
	| {status: 'completed'}
	| {status: 'cancelled'}
	| {status: 'partial'; failures: AdminItemFailure[]};

/** A command the user added to the context menu, such as a Dolphin service menu action */
export interface ContextAction {
	/** Stable identifier: the menu file name and the action id */
	id: string;
	name: string;
	/** Icon as a `data:` URL, when the icon theme has it */
	icon: string | null;
	/** Submenu the menu file groups its actions under */
	submenu: string | null;
}

export interface OpenWithApp {
	/** Platform-specific identifier (bundle ID on macOS, app name on Windows, desktop entry on Linux) */
	id: string;
	/** Human-readable display name */
	name: string;
	/** Optional app icon as a `data:` URL (PNG or SVG) */
	icon?: string;
	/** The configured default for this file type */
	is_default?: boolean;
}

/** Result of opening a file */
export type OpenResult =
	| {status: 'success'}
	| {status: 'file_not_found'; path: string}
	| {status: 'app_not_found'; app_id: string}
	| {status: 'permission_denied'; path: string}
	| {status: 'platform_error'; message: string};

/** Menu item state for native menus */
export interface MenuItemState {
	/** Unique identifier for the menu item */
	id: string;
	/** Whether the menu item is enabled */
	enabled: boolean;
}

export const PlatformContext = createContext<Platform | undefined>(undefined);

export function usePlatform(): Platform {
	const ctx = useContext(PlatformContext);
	if (!ctx) {
		throw new Error(
			'usePlatform must be used within a PlatformProvider. Make sure PlatformProvider is mounted above this component.'
		);
	}
	return ctx;
}

export function PlatformProvider({
	platform,
	children
}: PropsWithChildren<{platform: Platform}>) {
	const {t} = useTranslation('common');
	return (
		<PlatformContext.Provider value={platform}>
			<ControlLabels.Provider value={{
				close: t('controls.close'),
				cancel: t('controls.cancel'),
				closeTab: t('controls.closeTab'),
				search: t('controls.search'),
				clear: t('controls.clear'),
				showPassword: t('controls.showPassword'),
				hidePassword: t('controls.hidePassword'),
				latest: t('controls.latest'),
				decrease: t('controls.decrease'),
				increase: t('controls.increase'),
				value: t('controls.value'),
			}}>
				{children}
			</ControlLabels.Provider>
		</PlatformContext.Provider>
	);
}
