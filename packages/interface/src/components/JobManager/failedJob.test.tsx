/** A failed job says why in both lists: the popover and the Jobs screen. */
import {cleanup, fakeDaemon, mount, waitForText} from '../../__tests__/harness';
import {afterEach, expect, test} from 'bun:test';
import type {JobListItem} from './types';

const {JobCard} = await import('./components/JobCard');
const {JobRow} = await import('./JobsScreen/JobRow');

afterEach(cleanup);

const reason =
	'"studio" can mean this device or another one that is called Studio, so nothing was done. ' +
	'Write local://local/... for this device';
const failed = (name: string) =>
	({id: 'job-1', name, status: 'failed', progress: 0.4, error_message: reason}) as JobListItem;

for (const name of ['file_copy', 'delete_files']) {
	test(`${name} in the popover`, async () => {
		await mount(<JobCard job={failed(name)} />, {daemon: fakeDaemon({'query:devices.list': []})});
		await waitForText(reason);
		// The card has one line, so the whole text is in the tooltip.
		expect(document.querySelector('[title*="nothing was done"]')?.getAttribute('title')).toBe(reason);
	});

	test(`${name} on the Jobs screen, in full`, async () => {
		await mount(<JobRow job={failed(name)} />, {daemon: fakeDaemon({})});
		await waitForText(reason);
		const text = [...document.querySelectorAll('p')].find((p) => p.textContent === reason);
		expect(text?.className).not.toContain('truncate');
	});
}
