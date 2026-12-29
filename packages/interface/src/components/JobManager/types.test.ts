import {beforeAll, describe, expect, test} from 'bun:test';

import {i18n} from '../../i18n';
import {getJobDisplayName, getJobSubtext, getStatusBadge, isAwaitingAcceptance, type JobListItem} from './types';

beforeAll(() => i18n.changeLanguage('en'));

function job(name: string, actionType?: string, actionInput: unknown = null): JobListItem {
	return {
		id: 'job',
		name,
		device_id: 'device',
		status: 'completed',
		progress: 1,
		action_type: actionType ?? null,
		action_context: actionType
			? {
					action_type: actionType,
					initiated_at: '2026-12-08T00:00:00Z',
					initiated_by: null,
					action_input: actionInput as never,
					context: null
				}
			: null,
		created_at: '2026-12-08T00:00:00Z',
		started_at: null,
		completed_at: null
	} as JobListItem;
}

const physical = (path: string) => ({Physical: {device_slug: 'dev-s-imac', path}});

describe('getJobDisplayName', () => {
	test('a copy from the Explorer names its first source', () => {
		const name = getJobDisplayName(
			job('file_copy', 'files.copy', {
				sources: {paths: [physical('/Users/dev/WingTest/Fotos/foto1.jpg')]},
				destination: physical('/Users/dev/WingTest/Fotos/Album')
			})
		);
		expect(name).toBe("Copying 'foto1.jpg'");
	});

	test('a move names its first source, local or cloud', () => {
		expect(
			getJobDisplayName(
				job('file_copy', 'files.move', {sources: {paths: [{Local: {path: 'C:\\Docs\\a.txt'}}]}})
			)
		).toBe("Moving 'a.txt'");
		expect(
			getJobDisplayName(
				job('file_copy', 'files.move', {
					sources: {paths: [{Cloud: {service: 'S3', identifier: 'b', path: 'docs/b.txt'}}]}
				})
			)
		).toBe("Moving 'b.txt'");
	});

	test('a rename names the item it renames', () => {
		const name = getJobDisplayName(
			job('file_copy', 'files.rename', {
				target: physical('/Users/dev/WingTest/Fotos/Album/foto1.jpg'),
				new_name: 'copia.jpg'
			})
		);
		expect(name).toBe("Renaming 'foto1.jpg'");
	});

	test('a delete names its first target', () => {
		const name = getJobDisplayName(
			job('delete_files', 'files.delete', {
				targets: {paths: [physical('/Users/dev/WingTest/Fotos/Album/copia.jpg')]},
				options: {permanent: false, recursive: true}
			})
		);
		expect(name).toBe("Deleting 'copia.jpg'");
	});

	test('a folder path keeps its name with a trailing slash', () => {
		const name = getJobDisplayName(
			job('file_copy', 'files.copy', {sources: {paths: [physical('/Users/dev/Docs/')]}})
		);
		expect(name).toBe("Copying 'Docs'");
	});

	test('jobs without a context name their kind, never the internal job name', () => {
		expect(getJobDisplayName(job('file_copy'))).toBe('Copying files');
		expect(getJobDisplayName(job('delete_files'))).toBe('Deleting files');
		expect(getJobDisplayName(job('file_copy', 'files.copy', {sources: {paths: []}}))).toBe(
			'Copying files'
		);
		expect(getJobDisplayName(job('content_hash'))).toBe('Content Hash');
	});

	test('an added location shows its path', () => {
		expect(
			getJobDisplayName(job('indexer', 'locations.add', {path: physical('/srv/media')}))
		).toBe('Added location /srv/media');
	});
});

test('indexer cards use translated phases instead of daemon messages', () => {
	expect(
		getJobSubtext({
			...job('indexer'),
			status: 'running',
			current_phase: 'Processing',
			status_message: 'Processing entries (batch 3/8)'
		})
	).toBe('Processing entries');
});

test('a failed job says why', () => {
	const failed = {...job('delete_files'), status: 'failed'} as JobListItem;
	expect(getJobSubtext({...failed, error_message: 'The disk is full'})).toBe('The disk is full');
	expect(getJobSubtext(failed)).toBe('Job failed');
});

describe('a Wingdrop that waits for an answer', () => {
	const drop = (overrides: Partial<JobListItem>) =>
		({...job('wingdrop_send'), status: 'running', progress: 0, ...overrides}) as JobListItem;

	test('is waiting, not at 0%', () => {
		const waiting = drop({current_phase: 'Waiting'});
		expect(isAwaitingAcceptance(waiting)).toBe(true);
		expect(getJobSubtext(waiting)).toBe('Waiting for the other device to accept…');
		expect(getStatusBadge(waiting)).toBe('Waiting');
	});

	test('still waits in a reloaded list, which has no phase', () => {
		expect(getJobSubtext(drop({}))).toBe('Waiting for the other device to accept…');
	});

	test('acceptance ends the wait before the first byte', () => {
		const preparing = drop({current_phase: 'Sending', status_message: 'Preparing transfer'});
		expect(isAwaitingAcceptance(preparing)).toBe(false);
		expect(getJobSubtext(preparing)).toBe('Sending…');
	});

	test('sends once the files move', () => {
		const sending = drop({progress: 0.4, current_phase: 'Sending'});
		expect(isAwaitingAcceptance(sending)).toBe(false);
		expect(getJobSubtext(sending)).toBe('Sending…');
	});

	test('another job at zero is not waiting', () => {
		expect(isAwaitingAcceptance({...drop({}), name: 'file_copy'})).toBe(false);
	});
});
