import {describe, expect, test} from 'bun:test';

import {
	categoryAlert,
	DEFAULT_NOTIFICATIONS,
	isAutomaticJob,
	jobAlert,
	jobCategory,
	NOTIFICATION_CATEGORIES,
	notificationSettings,
	type NotificationSettings
} from './jobAlerts';

const settings = (change: Partial<NotificationSettings> = {}): NotificationSettings => ({
	...DEFAULT_NOTIFICATIONS,
	...change
});
const copy = {jobType: 'file_copy', actionType: 'files.copy'};
const rescan = {jobType: 'indexer', actionType: null};

describe('jobAlert', () => {
	test('announces a job a person started while the app is in the background', () => {
		expect(jobAlert(settings(), copy, false)).toEqual({notify: true, sound: true});
	});

	test('a focused app plays the sound and notifies only when asked to', () => {
		expect(jobAlert(settings(), copy, true)).toEqual({notify: false, sound: true});
		expect(jobAlert(settings({while_focused: true}), copy, true).notify).toBe(true);
	});

	test('work the core started by itself is silent until automatic tasks are included', () => {
		expect(jobAlert(settings(), rescan, false)).toEqual({notify: false, sound: false});
		expect(jobAlert(settings({automatic_jobs: true}), rescan, false)).toEqual({
			notify: true,
			sound: true
		});
	});

	test('the general switches turn off every category', () => {
		const off = settings({enabled: false, sounds: false});
		for (const jobType of ['file_copy', 'file_undo', 'ocr', 'unknown_job']) {
			expect(jobAlert(off, {jobType}, false)).toEqual({notify: false, sound: false});
		}
	});

	test('a category switch leaves the other categories alone', () => {
		const quiet = settings({
			categories: {...DEFAULT_NOTIFICATIONS.categories, transfers: {notify: true, sound: false}}
		});
		expect(jobAlert(quiet, copy, false)).toEqual({notify: true, sound: false});
		expect(jobAlert(quiet, {jobType: 'delete_files'}, false)).toEqual({notify: true, sound: true});
	});

	test('a core without these settings gets the defaults', () => {
		expect(jobAlert(undefined, copy, false)).toEqual({notify: true, sound: true});
		expect(jobAlert(undefined, rescan, false)).toEqual({notify: false, sound: false});
		expect(categoryAlert(null, 'wingdrop', true)).toEqual({notify: false, sound: true});
	});
});

test('undo, archives and Wingdrop count as started by a person without a recorded action', () => {
	for (const jobType of ['file_undo', 'archive_extract', 'wingdrop_send']) {
		expect(isAutomaticJob(jobType, undefined)).toBe(false);
	}
	expect(isAutomaticJob('indexer', 'locations.rescan')).toBe(false);
});

test('unknown job types fall under "other", and every category has a default', () => {
	expect(jobCategory('my_extension_job')).toBe('other');
	expect(Object.keys(DEFAULT_NOTIFICATIONS.categories).sort()).toEqual(
		[...NOTIFICATION_CATEGORIES].sort()
	);
});

test('what a core leaves out gets its default', () => {
	const settings = notificationSettings({sounds: false, categories: {undo: {sound: false}}});
	expect(settings.sounds).toBe(false);
	expect(settings.enabled).toBe(true);
	expect(settings.categories.undo).toEqual({notify: true, sound: false});
	expect(settings.categories.transfers).toEqual({notify: true, sound: true});
});
