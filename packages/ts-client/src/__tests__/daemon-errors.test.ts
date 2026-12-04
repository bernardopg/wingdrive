import {describe, expect, it} from 'bun:test';

import {WingDriveClient, describeDaemonError} from '../client';
import fixture from '../__fixtures__/daemon-errors.json';
import type {Transport} from '../transport';

/**
 * The daemon's error replies, recorded from a real RpcServer by
 * core/tests/daemon_rpc_test.rs. A change on the Rust side fails that test until
 * the fixture is updated, and then this one until the client still reads it.
 */
type Case = {name: string; response: {Error: unknown}; message: string};
const cases = fixture.cases as unknown as Case[];

class OneReply implements Transport {
	constructor(private reply: unknown) {}

	async sendRequest(): Promise<any> {
		return this.reply;
	}

	async subscribe(): Promise<() => void> {
		return () => {};
	}
}

describe('daemon error replies', () => {
	it('covers every recorded case', () => {
		expect(cases.length).toBeGreaterThan(0);
		for (const c of cases) {
			expect(Object.keys(c.response)).toEqual(['Error']);
		}
	});

	for (const c of cases) {
		it(`reads "${c.name}"`, async () => {
			expect(describeDaemonError(c.response.Error)).toBe(c.message);
			const client = new WingDriveClient(new OneReply(c.response));
			await expect(client.execute('query:test', {})).rejects.toThrow(c.message);
		});
	}
});
