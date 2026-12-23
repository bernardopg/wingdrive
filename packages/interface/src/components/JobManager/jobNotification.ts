/**
 * Desktop notifications for jobs that ended.
 *
 * Which jobs alert is decided by `jobAlert` in @wingdrive/ts-client from the person's
 * settings (Settings > Notifications); this module words the notification.
 */

/** Matches `NotificationKind` in apps/tauri/src-tauri/src/notifications.rs. */
export type DesktopNotificationKind = 'transferComplete' | 'transferError' | 'info';

/** Matches `NotificationRequest` in apps/tauri/src-tauri/src/notifications.rs. */
export interface DesktopNotificationRequest {
	title: string;
	body: string;
	kind: DesktopNotificationKind;
	/** Label of the action that brings WingDrive to the front. */
	openLabel?: string;
	/** Ask the system not to add a sound of its own; WingDrive plays its own or none. */
	silent?: boolean;
}

export type JobOutcome = 'completed' | 'failed';

type Translate = (key: string) => string;

/** The sound for a job that completed. */
export function completionSound(jobType: string): 'copy' | 'jobDone' {
	return jobType.toLowerCase().includes('copy') ? 'copy' : 'jobDone';
}

/** Builds the notification for a job that ended with `outcome`. */
export function buildJobNotification(
	outcome: JobOutcome,
	jobName: string,
	t: Translate,
	silent = true
): DesktopNotificationRequest {
	return {
		title: t(
			outcome === 'completed'
				? 'dialogs:jobs.notificationCompleted'
				: 'dialogs:jobs.jobFailed'
		),
		body: jobName,
		kind: outcome === 'completed' ? 'transferComplete' : 'transferError',
		openLabel: t('dialogs:jobs.notificationOpen'),
		silent
	};
}

/** Whether the WingDrive window has the user's attention right now. */
export function isWindowFocused(): boolean {
	if (typeof document === 'undefined') return true;
	return !document.hidden && document.hasFocus();
}

/** How long one window keeps the right to announce an event, so late windows still see it. */
const CLAIM_MS = 10_000;
/** The head start of a focused window over the others. */
const UNFOCUSED_DELAY_MS = 150;

/**
 * Runs `alert` in one window only. Every open window (main, Settings, Jobs) receives the same
 * job events, so each finished job played its sound once per window. A focused window goes
 * first: when Settings is in front, the main window must not treat the app as unattended.
 */
export function alertOnce(key: string, focused: boolean, alert: () => void) {
	const locks = typeof navigator === 'undefined' ? undefined : navigator.locks;
	if (!locks) {
		alert();
		return;
	}
	const claim = () => {
		locks
			.request(`wingdrive-alert-${key}`, {ifAvailable: true}, async (lock) => {
				if (!lock) return;
				alert();
				await new Promise((resolve) => setTimeout(resolve, CLAIM_MS));
			})
			.catch((error) => console.warn('Could not announce', key, error));
	};
	if (focused) claim();
	else setTimeout(claim, UNFOCUSED_DELAY_MS);
}
