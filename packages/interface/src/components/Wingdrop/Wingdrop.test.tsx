/** Receiving with Wingdrop: the prompt, trusted devices and files on their way in. */
import {
	allByRole,
	button,
	byRole,
	cleanup,
	click,
	fakeDaemon,
	mount,
	press,
	run,
	settle,
	waitFor,
	waitForText,
	type Answer
} from '../../__tests__/harness';
import {afterEach, describe, expect, test} from 'bun:test';
import {StrictMode} from 'react';
import type {WingdropIncoming, WingdropOffer, WingdropPeer} from '@wingdrive/ts-client';

const {Dialogs, Toaster} = await import('@wingdrive/primitives');
const {WingdropOffers} = await import('./WingdropOffers');
const {TrustedDevices} = await import('./TrustedDevices');
const {IncomingDrops} = await import('./IncomingDrops');

const PEERS = 'query:network.wingdrop.peers';
const TRUST = 'action:network.wingdrop.trust.input';
const RESPOND = 'action:network.wingdrop.respond.input';

afterEach(cleanup);

const peer = (overrides: Partial<WingdropPeer> = {}): WingdropPeer => ({
	device_id: 'phone',
	device_name: 'Phone',
	is_connected: true,
	auto_accept: false,
	auto_accept_since: null,
	...overrides
});
let nextOffer = 0;
const offer = (overrides: Partial<WingdropOffer> = {}): WingdropOffer => ({
	id: `offer-${++nextOffer}`,
	from_device_id: 'phone',
	from_device_name: 'Phone',
	items: [{name: 'photo.jpg', size: 2048, is_dir: false} as WingdropOffer['items'][number]],
	total_bytes: 2048,
	file_count: 1,
	expires_at: '2026-12-22T00:00:00Z',
	auto_accepted: false,
	...overrides
});
const config = (wingdrop: object = {}) => ({
	wingdrop: {enabled: true, review_senders: false, destination: null, effective_destination: '/home/user/Downloads', ...wingdrop}
});

/** A daemon with one paired phone that keeps the switch it is given. */
function daemonWith(peers: WingdropPeer[], answers: Record<string, Answer> = {}) {
	let current = peers;
	return fakeDaemon({
		[PEERS]: () => current,
		[TRUST]: (input: unknown) => {
			const {device_id, auto_accept} = input as {device_id: string; auto_accept: boolean};
			current = current.map((item) => (item.device_id === device_id ? {...item, auto_accept} : item));
			return current.find((item) => item.device_id === device_id);
		},
		[RESPOND]: {destinations: []},
		'query:network.wingdrop.incoming': [],
		'query:config.app.get': config(),
		...answers
	});
}

const page = (child: React.ReactNode) => (
	<>
		{child}
		<Dialogs />
		<Toaster />
	</>
);
const trustSwitch = () => byRole('switch', 'Accept files from Phone automatically');

describe('TrustedDevices', () => {
	test('asks before it trusts a device, and does nothing when you cancel', async () => {
		const daemon = daemonWith([peer()]);
		await mount(page(<TrustedDevices />), {daemon});
		await waitForText('Asks you each time');
		await click(trustSwitch());
		await waitForText('Its files are saved in /home/user/Downloads without asking');
		await click(button('Cancel'));
		expect(daemon.callsTo(TRUST)).toEqual([]);
		expect(trustSwitch().getAttribute('aria-checked')).toBe('false');
	});

	test('trusts a device once you confirm', async () => {
		const daemon = daemonWith([peer()]);
		await mount(page(<TrustedDevices />), {daemon});
		await waitForText('Asks you each time');
		await click(trustSwitch());
		await click(await waitFor(() => allByRole('button', 'Accept automatically')[0]));
		await waitForText('Accepted automatically');
		expect(daemon.callsTo(TRUST)).toEqual([{device_id: 'phone', auto_accept: true}]);
		expect(trustSwitch().getAttribute('aria-checked')).toBe('true');
	});

	test('revokes at once, also while this device receives nothing', async () => {
		const daemon = daemonWith([peer({auto_accept: true})], {'query:config.app.get': config({enabled: false})});
		await mount(page(<TrustedDevices />), {daemon});
		await waitForText('This device is not receiving files');
		await click(trustSwitch());
		await waitForText('Asks you each time');
		expect(daemon.callsTo(TRUST)).toEqual([{device_id: 'phone', auto_accept: false}]);
		expect((trustSwitch() as HTMLButtonElement).disabled).toBe(true);
	});

	test('keeps the focus while it saves, and saves once', async () => {
		let answer = () => {};
		const daemon = daemonWith([peer({auto_accept: true})], {
			[TRUST]: () => new Promise((resolve) => (answer = () => resolve(peer())))
		});
		await mount(page(<TrustedDevices />), {daemon});
		await waitForText('Accepted automatically');
		trustSwitch().focus();
		await click(trustSwitch());
		await waitFor(() => daemon.callsTo(TRUST).length);
		await click(trustSwitch());
		expect((trustSwitch() as HTMLButtonElement).disabled).toBe(false);
		expect(document.activeElement).toBe(trustSwitch());
		expect(daemon.callsTo(TRUST)).toHaveLength(1);
		answer();
		await waitForText('You will be asked before files from Phone are saved');
	});

	test('keeps the switch and shows the error when the daemon refuses', async () => {
		const daemon = daemonWith([peer({auto_accept: true})], {
			[TRUST]: () => {
				throw new Error('storage failure');
			}
		});
		await mount(page(<TrustedDevices />), {daemon});
		await waitForText('Accepted automatically');
		await click(trustSwitch());
		await waitForText('Could not change this for Phone: storage failure');
		expect(trustSwitch().getAttribute('aria-checked')).toBe('true');
	});

	test('says so when the devices cannot be read', async () => {
		const daemon = daemonWith([], {
			[PEERS]: () => {
				throw new Error('networking not running');
			}
		});
		await mount(page(<TrustedDevices />), {daemon});
		await waitForText('Could not load the devices: networking not running');
		daemon.answer(PEERS, [peer()]);
		await click(button('Try again'));
		await waitForText('Asks you each time');
	});
});

describe('WingdropOffers', () => {
	test('says once that the switch for every device is gone', async () => {
		const update = 'action:config.app.update.input';
		let review = true;
		const daemon = daemonWith([peer()], {
			'query:config.app.get': () => config({review_senders: review}),
			[update]: () => {
				review = false;
				return {success: true, requires_restart: false, message: ''};
			}
		});
		await mount(page(<WingdropOffers />), {daemon});
		await waitForText('Paired devices ask again before sending files');
		expect(daemon.callsTo(update)).toEqual([]);
		await click(button('Keep asking'));
		await waitFor(() => daemon.callsTo(update).length, 'notice closed');
		expect(daemon.callsTo(update)).toEqual([{wingdrop_review_senders: false}]);
		expect(daemon.callsTo(TRUST)).toEqual([]);
		await waitFor(() => !allByRole('dialog').length, 'dialog closed');
	});

	test('keeps a failed acceptance open for another answer', async () => {
		const daemon = daemonWith([], {
			[RESPOND]: (input: unknown) => {
				if ((input as {accept: boolean}).accept) throw new Error('Disk full');
				return {destinations: []};
			}
		});
		await mount(page(<WingdropOffers />), {daemon});
		const received = offer();
		await run(() => daemon.emit({WingdropOffered: {offer: received}}));
		await waitForText('Phone wants to send you files');
		await click(button('Accept'));
		await waitForText('Disk full');
		await click(button('Decline'));
		await waitFor(() => daemon.callsTo(RESPOND).length === 2, 'decline after a failed accept');
		expect(daemon.callsTo(RESPOND)[1]).toEqual({drop_id: received.id, accept: false});
	});

	test('Escape leaves the offer available for review and only Decline rejects it', async () => {
		const received = offer();
		const daemon = daemonWith([], {
			'query:network.wingdrop.incoming': [{
				offer: received, state: 'pending', destinations: [], received_bytes: 0, received_files: 0
			}]
		});
		await mount(page(<><WingdropOffers /><IncomingDrops /></>), {daemon});
		await waitForText('Phone wants to send you files');
		await press(document.activeElement ?? document.body, 'Escape', {code: 'Escape'});
		await waitFor(() => !allByRole('dialog').length, 'offer dismissed');
		expect(daemon.callsTo(RESPOND)).toEqual([]);
		await click(button('Review'));
		await waitForText('Phone wants to send you files');
		await click(button('Decline'));
		await waitFor(() => daemon.callsTo(RESPOND).length, 'decline');
		expect(daemon.callsTo(RESPOND)).toEqual([{drop_id: received.id, accept: false}]);
	});

	test('closes when the offer is answered on another client, without answering again', async () => {
		const received = offer();
		const drop = {offer: received, state: 'pending', destinations: [], received_bytes: 0, received_files: 0};
		const daemon = daemonWith([], {'query:network.wingdrop.incoming': () => [{...drop}]});
		// Only the window with the list: the prompt opened from it has to close there too.
		await mount(page(<IncomingDrops />), {daemon});
		await waitFor(() => allByRole('button', 'Review')[0], 'the offer');
		await click(button('Review'));
		await waitForText('Phone wants to send you files');
		drop.state = 'receiving';
		await run(() => daemon.emit({WingdropUpdated: {drop_id: received.id, status: {status: 'accepted'}}}));
		await waitFor(() => !allByRole('dialog').length, 'prompt closed');
		expect(daemon.callsTo(RESPOND)).toEqual([]);
	});

	test('StrictMode effect replay never answers for the user', async () => {
		const daemon = daemonWith([]);
		await mount(<StrictMode>{page(<WingdropOffers />)}</StrictMode>, {daemon});
		const received = offer();
		await run(() => daemon.emit({WingdropOffered: {offer: received}}));
		await waitForText('Phone wants to send you files');
		await settle();
		expect(daemon.callsTo(RESPOND)).toEqual([]);
		await click(button('Decline'));
		await waitFor(() => daemon.callsTo(RESPOND).length, 'decline');
		expect(daemon.callsTo(RESPOND)).toEqual([{drop_id: received.id, accept: false}]);
	});

	test('asks about an offer and can trust its sender', async () => {
		const daemon = daemonWith([peer()]);
		await mount(page(<WingdropOffers />), {daemon});
		const received = offer();
		await run(() => daemon.emit({WingdropOffered: {offer: received}}));
		await waitForText('Phone wants to send you files');
		const always = await waitFor(() => allByRole('checkbox')[0]);
		await click(always);
		await waitForText('Anyone who can use that device can send you files');
		await click(button('Accept'));
		await waitFor(() => daemon.callsTo(TRUST).length, 'trust');
		expect(daemon.callsTo(RESPOND)).toEqual([{drop_id: received.id, accept: true}]);
		expect(daemon.callsTo(TRUST)).toEqual([{device_id: 'phone', auto_accept: true}]);
	});

	test('accepting without the checkbox trusts nobody', async () => {
		const daemon = daemonWith([peer()]);
		await mount(page(<WingdropOffers />), {daemon});
		await run(() => daemon.emit({WingdropOffered: {offer: offer()}}));
		await waitForText('Phone wants to send you files');
		await click(button('Accept'));
		await waitFor(() => daemon.callsTo(RESPOND).length, 'answer');
		await settle();
		expect(daemon.callsTo(TRUST)).toEqual([]);
	});

	test('a pause does not look like an ending', async () => {
		const received = offer();
		const daemon = daemonWith([], {
			'query:network.wingdrop.incoming': [
				{offer: received, state: 'paused', destinations: [], received_bytes: 512, received_files: 0}
			]
		});
		await mount(page(<WingdropOffers />), {daemon});
		await waitFor(() => daemon.callsTo('query:network.wingdrop.incoming').length, 'the drops');
		for (const status of ['paused', 'resumed'] as const) {
			await run(() => daemon.emit({WingdropUpdated: {drop_id: received.id, status: {status}}}));
		}
		await settle();
		expect(document.body.textContent).not.toContain('Phone');
		// Known since the pause, so the ending still names the sender.
		await run(() =>
			daemon.emit({WingdropUpdated: {drop_id: received.id, status: {status: 'completed', paths: ['/tmp/photo.jpg']}}})
		);
		await waitForText('Received 1 file from Phone');
	});

	test('an offer accepted on arrival shows a toast and no prompt', async () => {
		const daemon = daemonWith([peer({auto_accept: true})]);
		await mount(page(<WingdropOffers />), {daemon});
		const received = offer({auto_accepted: true});
		await run(() => daemon.emit({WingdropOffered: {offer: received}}));
		await waitForText('Receiving 1 file from Phone, accepted automatically');
		await run(() => daemon.emit({WingdropUpdated: {drop_id: received.id, status: {status: 'accepted'}}}));
		expect(allByRole('dialog')).toEqual([]);
		expect(daemon.callsTo(RESPOND)).toEqual([]);
		await run(() =>
			daemon.emit({WingdropUpdated: {drop_id: received.id, status: {status: 'completed', paths: ['/tmp/photo.jpg']}}})
		);
		await waitForText('Received 1 file from Phone');
	});
});

describe('IncomingDrops', () => {
	const incoming = (overrides: Partial<WingdropIncoming>): WingdropIncoming => ({
		offer: offer(),
		state: 'receiving',
		cause: null,
		reason: null,
		destinations: [],
		received_files: 0,
		received_bytes: 512,
		...overrides
	});

	test('shows progress and stops a drop', async () => {
		const drop = incoming({});
		const daemon = fakeDaemon({
			'query:network.wingdrop.incoming': [drop],
			'action:network.wingdrop.cancel.input': {cancelled: true}
		});
		await mount(<IncomingDrops />, {daemon});
		const bar = await waitFor(() => allByRole('progressbar', 'Receiving from Phone')[0]);
		expect(bar.getAttribute('aria-valuenow')).toBe('25');
		await click(button('Stop'));
		expect(daemon.callsTo('action:network.wingdrop.cancel.input')).toEqual([{drop_id: drop.offer.id}]);
	});

	test('keeps a paused drop with its progress, and lets it be stopped', async () => {
		const drop = incoming({state: 'paused'});
		await mount(<IncomingDrops />, {daemon: fakeDaemon({'query:network.wingdrop.incoming': [drop]})});
		await waitForText('Paused until the sender is back, 512 B of 2 KB');
		expect(allByRole('progressbar', 'Receiving from Phone')[0]?.getAttribute('aria-valuenow')).toBe('25');
		expect(button('Stop')).toBeTruthy();
	});

	test('says why a drop ended', async () => {
		const daemon = fakeDaemon({
			'query:network.wingdrop.incoming': [incoming({state: 'cancelled', cause: 'unreachable', reason: 'The sending device stopped responding'})]
		});
		await mount(<IncomingDrops />, {daemon});
		await waitForText('Stopped: the other device stopped responding');
		expect(allByRole('progressbar')).toEqual([]);
	});

	test('takes no room without drops', async () => {
		const view = await mount(<IncomingDrops />, {daemon: fakeDaemon({'query:network.wingdrop.incoming': []})});
		expect(view.host.textContent).toBe('');
	});
});
