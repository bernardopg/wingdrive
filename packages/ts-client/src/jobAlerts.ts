/**
 * Which finished jobs deserve a system notification or a sound.
 *
 * The settings live in the core's app config (`config.app.get`, `notifications`), one per
 * device. Desktop, web and mobile share these rules, so a switch means the same everywhere.
 */
import type {
	NotificationCategory,
	NotificationsConfig
} from './generated/types';

/** The kinds of task in the order settings pages list them. */
export const NOTIFICATION_CATEGORIES = [
	'transfers',
	'deletions',
	'archives',
	'undo',
	'wingdrop',
	'indexing',
	'previews',
	'cloud',
	'sources',
	'analysis',
	'other'
] as const satisfies readonly NotificationCategory[];

/** Whether something shows a notification, and whether it plays a sound. */
export interface Alerts {
	notify: boolean;
	sound: boolean;
}

/** The settings with nothing left out; a core sends only what it knows. */
export type NotificationSettings = Required<Omit<NotificationsConfig, 'categories'>> & {
	categories: Record<NotificationCategory, Alerts>;
};

function everyCategory(alerts: (category: NotificationCategory) => Alerts) {
	return Object.fromEntries(
		NOTIFICATION_CATEGORIES.map((category) => [category, alerts(category)])
	) as Record<NotificationCategory, Alerts>;
}

/** What a core that predates these settings gets. Matches `NotificationsConfig::default`. */
export const DEFAULT_NOTIFICATIONS: NotificationSettings = {
	enabled: true,
	sounds: true,
	while_focused: false,
	automatic_jobs: false,
	interface_sounds: true,
	categories: everyCategory(() => ({notify: true, sound: true}))
};

/** The settings a core sent, with the defaults for what it left out. */
export function notificationSettings(
	config: NotificationsConfig | null | undefined
): NotificationSettings {
	const defaults = DEFAULT_NOTIFICATIONS;
	return {
		...defaults,
		...config,
		categories: everyCategory((category) => ({
			...defaults.categories[category],
			...config?.categories?.[category]
		}))
	};
}

const CATEGORY_BY_JOB: Record<string, NotificationCategory> = {
	file_copy: 'transfers',
	move_files: 'transfers',
	redundancy_protect: 'transfers',
	delete_files: 'deletions',
	archive_compress: 'archives',
	archive_extract: 'archives',
	file_undo: 'undo',
	wingdrop_send: 'wingdrop',
	indexer: 'indexing',
	thumbnail_generation: 'previews',
	thumbstrip_generation: 'previews',
	proxy_generation: 'previews',
	cloud_sync: 'cloud',
	google_photos_upload: 'cloud',
	google_photos_import: 'cloud',
	source_sync: 'sources',
	ocr: 'analysis',
	speech_to_text: 'analysis',
	gaussian_splat: 'analysis',
	duplicate_detection: 'analysis',
	search: 'analysis'
};

/** The settings category of a job type; extension jobs and unknown types are `other`. */
export function jobCategory(jobType: string): NotificationCategory {
	return CATEGORY_BY_JOB[jobType] ?? 'other';
}

/** Job types the core also starts by itself, as often as every few minutes. */
const SELF_STARTED_JOBS = new Set([
	'indexer',
	'thumbnail_generation',
	'thumbstrip_generation',
	'proxy_generation',
	'cloud_sync'
]);

/**
 * True for work nobody asked for. Only the types the core starts by itself count: several
 * others record no action although a person started them (undo, archives, Wingdrop).
 */
export function isAutomaticJob(jobType: string, actionType: string | null | undefined): boolean {
	return SELF_STARTED_JOBS.has(jobType) && !actionType;
}

export interface EndedJob {
	jobType: string;
	/** `action_context.action_type`, absent when the core started the job itself. */
	actionType?: string | null;
}

/** Whether a category may alert now. A focused app only notifies when the settings say so. */
export function categoryAlert(
	settings: NotificationsConfig | null | undefined,
	category: NotificationCategory,
	focused: boolean
): Alerts {
	const {enabled, sounds, while_focused, categories} = notificationSettings(settings);
	return {
		notify: enabled && categories[category].notify && (while_focused || !focused),
		sound: sounds && categories[category].sound
	};
}

/** Whether a job that just ended shows a notification, and whether it plays a sound. */
export function jobAlert(
	settings: NotificationsConfig | null | undefined,
	job: EndedJob,
	focused: boolean
): Alerts {
	const {automatic_jobs} = notificationSettings(settings);
	if (!automatic_jobs && isAutomaticJob(job.jobType, job.actionType)) {
		return {notify: false, sound: false};
	}
	return categoryAlert(settings, jobCategory(job.jobType), focused);
}
