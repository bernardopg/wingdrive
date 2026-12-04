import {GlobalRegistrator} from '@happy-dom/global-registrator';
import {describe, expect, it, mock} from 'bun:test';

// Registered once per test process and never unregistered: unregistering closes
// the window whose timers React's scheduler keeps using in the next test file.
if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();

const filters: unknown[] = [];
let emit: ((event: unknown) => void) | undefined;
let unsubscribed = 0;
const client = {
	subscribeFiltered: async (filter: unknown, handler: (event: unknown) => void) => {
		filters.push(filter);
		emit = handler;
		return () => {
			unsubscribed += 1;
		};
	}
};

// Bun module mocks leak into other test files, so keep the real exports.
const actualWingDrive = await import('../contexts/WingDriveContext');
mock.module('../contexts/WingDriveContext', () => ({
	...actualWingDrive,
	useWingDriveClient: () => client
}));

const {act} = await import('react');
const {createRoot} = await import('react-dom/client');
const {useEvent} = await import('./useEvent');

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

describe('useEvent', () => {
	it('subscribes to the daemon for its event types and stops on unmount', async () => {
		const seen: unknown[] = [];
		function Probe() {
			useEvent(['JobCompleted', 'JobFailed'], (event) => seen.push(event));
			return null;
		}
		const root = createRoot(document.createElement('div'));
		await act(async () => root.render(<Probe />));
		await new Promise((resolve) => setTimeout(resolve, 0));

		expect(filters).toHaveLength(1);
		expect((filters[0] as {event_types: string[]}).event_types).toEqual(['JobCompleted', 'JobFailed']);

		emit!({JobCompleted: {job_id: '1'}});
		emit!({JobProgress: {job_id: '1'}});
		emit!(null);
		emit!({JobFailed: {job_id: '2'}});
		expect(seen).toEqual([{JobCompleted: {job_id: '1'}}, {JobFailed: {job_id: '2'}}]);

		await act(async () => root.unmount());
		expect(unsubscribed).toBe(1);
	});
});
