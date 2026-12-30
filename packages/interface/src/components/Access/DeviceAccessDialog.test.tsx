import {afterEach, describe, expect, test} from 'bun:test';
import {allByRole, button, cleanup, click, fakeDaemon, mount, openDialog, run, waitFor, waitForText, type Answer} from '../../__tests__/harness';
import {
	deviceAccess,
	deviceLibrary,
	DEVICES,
	pairedDevice,
	pairedDevices,
	pick,
	SET_DEVICE,
	unknownMethod
} from '../../__tests__/accessFixtures';
import type {DeviceAccess, SetDeviceAccessOutput} from '@wingdrive/ts-client';

const {Dialogs} = await import('@wingdrive/primitives');
const {openDeviceAccess} = await import('./DeviceAccessDialog');

afterEach(cleanup);

const page = () => document.body.textContent ?? '';
const radio = (value: string) => document.body.querySelector<HTMLInputElement>(`input[type=radio][value=${value}]`)!;
const select = (label: string) =>
	[...document.body.querySelectorAll('select')].find((element) => element.getAttribute('aria-label') === label)!;
const save = () => button('Save') as HTMLButtonElement;

async function open(devices: Answer, answers: Record<string, Answer> = {}, {asked = false, language = 'en'} = {}) {
	const daemon = fakeDaemon({
		[DEVICES]: devices,
		'query:network.devices.list': pairedDevices(pairedDevice()),
		...answers
	});
	await mount(<Dialogs />, {daemon, language});
	await openDialog(() => openDeviceAccess('phone', 'Phone', asked));
	return daemon;
}

/** A core that stores each answer and gives back `after`. */
async function openWith(before: DeviceAccess, after: SetDeviceAccessOutput) {
	let current = before;
	return open(() => [current], {
		[SET_DEVICE]: () => {
			current = after.access;
			return after;
		}
	});
}

describe('what may this device see', () => {
	test('nothing is selected before somebody answered, and closing sends nothing', async () => {
		const daemon = await open([deviceAccess()]);
		await waitForText('Waiting for your answer');
		expect(document.querySelector('[role=dialog]')).not.toBeNull();
		expect(page()).toContain('What may this device see?');
		for (const text of ['Everything. This is my device.', 'Only what I choose', 'Nothing, only Wingdrop']) {
			expect(page()).toContain(text);
		}
		for (const value of ['everything', 'chosen', 'nothing']) expect(radio(value).checked).toBe(false);
		expect(save().disabled).toBe(true);
		await click(button('Not now'));
		await waitFor(() => !document.querySelector('[role=dialog]'), 'the dialog to close');
		expect(daemon.callsTo(SET_DEVICE)).toEqual([]);
	});

	test('the safe answer has no danger colour', async () => {
		await open([deviceAccess()]);
		await waitFor(() => radio('nothing'), 'the answers');
		await click(radio('nothing'));
		expect(radio('nothing').closest('label')!.outerHTML).not.toMatch(/status-(?:error|warning)/);
		expect(save().className).not.toContain('status-error');
	});

	test('says the two things that people get wrong', async () => {
		await open([deviceAccess()]);
		await waitForText('Phone keeps what it already copied');
		await click(radio('chosen'));
		expect(page()).toContain('does not take away what “Every paired device” gives');
	});

	test('everything is sent for a device of your own', async () => {
		const after = deviceAccess({choice: {everything: 'editor'}, libraries: [deviceLibrary({role: 'editor', given: 'editor'})]});
		const daemon = await openWith(deviceAccess(), {access: after, unchanged: []});
		await waitFor(() => radio('everything'), 'the answers');
		await click(radio('everything'));
		await click(save());
		await waitForText('Saved. Phone may use every library that this computer manages');
		expect(daemon.callsTo(SET_DEVICE)).toEqual([{device_id: 'phone', choice: {type: 'everything', role: 'editor'}}]);
		expect(page()).toContain('Now: Can edit (given to this device)');
		expect(page()).not.toContain('Your choice does not count here');
	});

	test('each library gets its role, and the others are not sent', async () => {
		const libraries = [deviceLibrary(), deviceLibrary({library_id: 'work', library_name: 'Work'})];
		const after = deviceAccess({choice: 'chosen', libraries: [libraries[0]!, {...libraries[1]!, role: 'viewer', given: 'viewer'}]});
		const daemon = await openWith(deviceAccess({libraries}), {access: after, unchanged: []});
		await waitFor(() => radio('chosen'), 'the answers');
		await click(radio('chosen'));
		await pick(select('What Phone may do in Work'), 'viewer');
		await click(save());
		await waitForText('This is what Phone may use now');
		expect(daemon.callsTo(SET_DEVICE)).toEqual([
			{device_id: 'phone', choice: {type: 'libraries', libraries: [{library_id: 'work', role: 'viewer'}]}}
		]);
	});

	test('shows the answer of the core, not the click, and says why a library stays', async () => {
		const libraries = [
			deviceLibrary({role: 'editor', every_paired_device: 'editor'}),
			deviceLibrary({library_id: 'dad', library_name: 'Dad', can_change: false, manager_name: 'Server', role: 'viewer', given: 'viewer'})
		];
		const access = deviceAccess({choice: 'chosen', libraries});
		await openWith(deviceAccess({choice: {everything: 'editor'}, libraries}), {
			access,
			unchanged: [
				{library_id: 'library-1', library_name: 'Photos', cause: {type: 'every_paired_device', role: 'editor'}, reason: 'English for the command line'},
				{library_id: 'dad', library_name: 'Dad', cause: {type: 'not_manager', manager_name: 'Server'}, reason: 'English for the command line'},
				{library_id: 'old', library_name: 'Old', cause: {type: 'no_manager_yet'}, reason: 'English for the command line'},
				{library_id: 'own', library_name: 'Own', cause: {type: 'manager'}, reason: 'English for the command line'}
			]
		});
		await waitFor(() => radio('chosen'), 'the answers');
		await click(radio('chosen'));
		await pick(select('What Phone may do in Photos'), 'viewer');
		await click(save());
		await waitForText('Your choice does not count here');
		expect(page()).toContain('“Photos”: every paired device has “Can edit” there.');
		expect(page()).toContain('“Dad”: Server manages this library. Change it there.');
		expect(page()).toContain('“Old”: it is on several devices and nobody manages it yet.');
		expect(page()).toContain('“Own”: this device manages the library itself.');
		expect(page()).not.toContain('English for the command line');
		expect(page()).toContain('Now: Can edit (given to every paired device)');
		await click(button('Change the answer'));
		expect(radio('chosen').checked).toBe(true);
	});

	test('says where a role comes from and who can change it', async () => {
		await open([
			deviceAccess({
				choice: 'chosen',
				libraries: [
					deviceLibrary({role: 'editor', given: 'editor', every_paired_device: 'editor'}),
					deviceLibrary({library_id: 'dad', library_name: 'Dad', can_change: false, manager_name: 'Server', role: 'viewer', given: 'viewer'}),
					deviceLibrary({library_id: 'old', library_name: 'Old', can_change: false, manager_name: null}),
					deviceLibrary({library_id: 'own', library_name: 'Own', can_change: false, manager_name: 'Phone', role: 'manager', given: 'manager'})
				]
			})
		]);
		await waitForText('given to this device and to every paired device');
		expect(page()).toContain('Server manages this library. Change it there.');
		expect(page()).toContain('nobody manages it yet. Choose that first');
		expect(page()).toContain('Phone manages this library itself.');
		expect(page()).toContain('Now: Manages this library');
		// Only the library that this computer can change has a choice.
		expect(document.body.querySelectorAll('select')).toHaveLength(1);
		expect(select('What Phone may do in Photos').options[0]!.textContent).toBe('Like every paired device');
	});

	test('warns before this computer becomes the only manager, and promises no recovery', async () => {
		await open([deviceAccess({libraries: [deviceLibrary({manager_name: null})]})]);
		await waitFor(() => radio('chosen'), 'the answers');
		await click(radio('chosen'));
		expect(page()).not.toContain('This computer then manages');
		await pick(select('What Phone may do in Photos'), 'viewer');
		expect(page()).toContain('This computer then manages “Photos”.');
		expect(page()).toContain('nobody can change it');
		await click(radio('nothing'));
		expect(page()).not.toContain('This computer then manages');
		await click(radio('everything'));
		expect(page()).toContain('This computer then manages “Photos”.');
	});

	test('a refused change keeps the answer that counts', async () => {
		await open([deviceAccess({choice: 'nothing'})], {
			[SET_DEVICE]: () => {
				throw new Error('Internal error: disk full');
			}
		});
		await waitFor(() => radio('nothing')?.checked, 'the present answer');
		await click(radio('everything'));
		await click(save());
		await waitForText('That did not work: Internal error: disk full');
		expect(page()).not.toContain('Saved.');
	});

	test('another answer arrives without a reload', async () => {
		const daemon = await open([deviceAccess({choice: 'nothing'})]);
		await waitFor(() => radio('nothing')?.checked, 'the present answer');
		daemon.answer(DEVICES, [deviceAccess({choice: 'chosen', libraries: [deviceLibrary({role: 'viewer', given: 'viewer'})]})]);
		await run(() => daemon.emit({AccessChanged: {library_id: null, device_id: 'phone'}}));
		await waitFor(() => radio('chosen').checked, 'the new answer');
		expect(select('What Phone may do in Photos').value).toBe('viewer');
	});

	test('a result that is out of date gives way to the present state', async () => {
		const access = deviceAccess({choice: 'nothing'});
		const daemon = await openWith(deviceAccess(), {access, unchanged: []});
		await waitFor(() => radio('nothing'), 'the answers');
		await click(radio('nothing'));
		await click(save());
		await waitForText('Saved. Phone sees none of your libraries');
		daemon.answer(DEVICES, [deviceAccess({choice: {everything: 'editor'}})]);
		await run(() => daemon.emit({AccessChanged: {library_id: null, device_id: 'phone'}}));
		await waitFor(() => radio('everything')?.checked, 'the present state');
		expect(page()).not.toContain('Saved.');
	});

	test('a device that asked, one that was introduced, and one that is offline', async () => {
		await open([deviceAccess({introduced: true})], {
			'query:network.devices.list': pairedDevices(pairedDevice({isConnected: false}))
		}, {asked: true});
		await waitForText('Phone asked for your libraries');
		expect(page()).toContain('Give it access only if you know it.');
		expect(page()).toContain('Phone is offline. It learns about your choice when it connects again.');
	});

	test('"everything" that the command line gave for viewing keeps its role', async () => {
		const access = deviceAccess({choice: {everything: 'viewer'}});
		const daemon = await openWith(access, {access, unchanged: []});
		await waitFor(() => radio('everything')?.checked, 'the present answer');
		expect(select('What Phone may do in all libraries').value).toBe('viewer');
		await click(radio('nothing'));
		await click(radio('everything'));
		await click(save());
		await waitForText('Saved.');
		expect(daemon.callsTo(SET_DEVICE)).toEqual([{device_id: 'phone', choice: {type: 'everything', role: 'viewer'}}]);
	});

	test('without a library there is still an answer to give', async () => {
		await open([deviceAccess({libraries: []})]);
		await waitFor(() => radio('chosen'), 'the answers');
		await click(radio('chosen'));
		expect(page()).toContain('No library is open on this computer.');
	});
});

describe('when there is nothing to show', () => {
	test('an older core needs an update, which is no error and no empty list', async () => {
		await open(unknownMethod('query:access.devices'));
		await waitForText('This window is connected to an older WingDrive. Update WingDrive on that computer.');
		expect(allByRole('button', 'Try again')).toHaveLength(0);
		expect(allByRole('button', 'Save')).toHaveLength(0);
		expect(page()).not.toContain('Unknown method');
	});

	test('loading, then a failure that can be repeated', async () => {
		let release = () => {};
		let fail = true;
		await open(async () => {
			await new Promise<void>((resolve) => (release = resolve));
			if (fail) throw new Error('Failed to fetch');
			return [deviceAccess()];
		});
		await waitForText('Loading…');
		await run(() => release());
		await waitForText('Check that WingDrive is running');
		fail = false;
		await click(button('Try again'));
		await run(() => release());
		await waitFor(() => radio('nothing'), 'the answers');
	});

	test('a device that is not paired any more', async () => {
		await open([]);
		await waitForText('This device is not paired with this computer.');
	});

	test('in Portuguese', async () => {
		await open([deviceAccess()], {}, {language: 'pt'});
		await waitForText('O que este dispositivo pode ver?');
		for (const text of ['Tudo. Este dispositivo é meu.', 'Só o que eu escolher', 'Nada, só Wingdrop', 'Esperando a sua resposta']) {
			expect(page()).toContain(text);
		}
	});
});
