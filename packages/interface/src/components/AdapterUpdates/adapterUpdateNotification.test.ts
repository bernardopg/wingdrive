import {describe, expect, it} from 'bun:test';
import type {AdapterUpdateNotice} from '@wingdrive/ts-client';

import {adapterUpdatesFrom, buildAdapterUpdateNotification} from './adapterUpdateNotification';

const t = (key: string, options?: Record<string, unknown>) =>
	options ? `${key} ${JSON.stringify(options)}` : key;

function notice(id: string, extra: Partial<AdapterUpdateNotice> = {}): AdapterUpdateNotice {
	return {id, name: id[0]!.toUpperCase() + id.slice(1), installed: '1.0.0', available: '1.1.0', security: false, needs_consent: false, ...extra};
}

describe('adapter update notifications', () => {
	it('reads the event payload and ignores other events', () => {
		expect(adapterUpdatesFrom({AdapterUpdatesAvailable: {updates: [notice('notes')]}})).toEqual({
			updates: [notice('notes')],
			installed: []
		});
		expect(adapterUpdatesFrom({JobProgress: {}})).toBeNull();
		expect(adapterUpdatesFrom(null)).toBeNull();
	});

	it('names each new version, and flags security fixes and pending consent', () => {
		const request = buildAdapterUpdateNotification(
			{updates: [notice('notes', {security: true}), notice('mail', {needs_consent: true})], installed: []},
			t
		)!;
		expect(request.title).toBe('adapterUpdates.title {"count":2}');
		expect(request.body.split('\n')).toEqual([
			'Notes 1.1.0, Mail 1.1.0',
			'adapterUpdates.security',
			'adapterUpdates.consent'
		]);
		expect(request.kind).toBe('info');
		expect(request.openLabel).toBe('adapterUpdates.open');
	});

	it('reports automatic installs on their own', () => {
		const request = buildAdapterUpdateNotification({updates: [], installed: [notice('notes')]}, t)!;
		expect(request.title).toBe('adapterUpdates.installedTitle {"count":1}');
		expect(request.body).toBe('adapterUpdates.installed {"names":"Notes 1.1.0"}');
	});

	it('shows nothing for an empty event', () => {
		expect(buildAdapterUpdateNotification({updates: [], installed: []}, t)).toBeNull();
	});
});
