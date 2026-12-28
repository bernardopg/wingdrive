import './setup';
import {QueryClient, QueryObserver} from '@tanstack/react-query';
import {afterEach, describe, expect, it, jest} from 'bun:test';
import type {DirectoryListingInput, Event} from '../../generated/types';
import {scheduleOrderRefetch} from '../listingOrder';
import {handleResourceEvent, type UseNormalizedQueryOptions} from '../useNormalizedQuery';

const folder = {Physical: {device_slug: 'workstation', path: '/docs'}};
const file = (name: string) => ({
	id: name,
	name,
	wing_path: {Physical: {device_slug: 'workstation', path: `/docs/${name}.txt`}}
});
const input: DirectoryListingInput = {path: folder, limit: null, include_hidden: false, sort_by: 'name', folders_first: true};
const options: UseNormalizedQueryOptions<DirectoryListingInput> = {
	query: 'files.directory_listing',
	input,
	resourceType: 'file',
	pathScope: folder
};
const queryKey = ['query:files.directory_listing', 'library-id', input];

/** A folder on the daemon, listed by name. A `held` answer waits for `release`, any other takes `answerMs`. */
function openFolder(names: string[], {held = false, answerMs = 0, overrides = {}} = {}) {
	const queryClient = new QueryClient();
	const daemon = {names, fetches: 0, release: () => {}};
	const observer = new QueryObserver(queryClient, {
		queryKey,
		queryFn: async () => {
			daemon.fetches += 1;
			const files = [...daemon.names].sort().map(file);
			if (held) await new Promise<void>((resolve) => { daemon.release = resolve; });
			else if (answerMs) await new Promise((resolve) => setTimeout(resolve, answerMs));
			return {files, total_count: files.length, has_more: false};
		}
	});
	const close = observer.subscribe(() => {});
	const send = (event: Event) => handleResourceEvent(event, {...options, ...overrides}, queryKey, queryClient);
	return {
		daemon,
		close,
		send,
		queryClient,
		listed: () => queryClient.getQueryData<{files: {id: string}[]}>(queryKey)?.files.map(({id}) => id),
		create: (name: string) => {
			daemon.names = [...daemon.names, name];
			send({ResourceChangedBatch: {resource_type: 'file', resources: [file(name)]}});
		}
	};
}
/** Lets promises and the timers of React Query run. */
const advance = async (ms: number) => {
	for (let left = ms; left >= 0; left -= 10) {
		jest.advanceTimersByTime(10);
		for (let i = 0; i < 10; i++) await Promise.resolve();
	}
};

describe('the order of a listing that merges live updates', () => {
	afterEach(() => {
		jest.useRealTimers();
	});

	it('shows a new file at once and puts it in its place with one fetch', async () => {
		jest.useFakeTimers();
		const open = openFolder(['alpha', 'golf']);
		await advance(20);
		expect(open.listed()).toEqual(['alpha', 'golf']);

		open.create('delta');
		open.create('charlie');
		expect(open.listed()).toEqual(['alpha', 'golf', 'delta', 'charlie']);
		await advance(400);
		expect(open.listed()).toEqual(['alpha', 'charlie', 'delta', 'golf']);
		expect(open.daemon.fetches).toBe(2);

		// Changes and deletions of listed files, a new ID for one of them and other resources fetch nothing.
		open.send({ResourceChanged: {resource_type: 'file', resource: {...file('delta'), size: 5}}});
		open.send({ResourceDeleted: {resource_type: 'file', resource_id: 'alpha'}});
		open.send({
			ResourceChanged: {
				resource_type: 'file',
				resource: {...file('golf'), id: 'golf-2'},
				metadata: {alternate_ids: ['golf'], no_merge_fields: [], affected_paths: []}
			}
		});
		open.send({ResourceChanged: {resource_type: 'tag', resource: {id: 'red'}}});
		await advance(1000);
		expect(open.listed()).toEqual(['charlie', 'delta', 'golf-2']);
		expect(open.daemon.fetches).toBe(2);
		open.close();
	});

	it.each([
		['ten files a second', 100],
		['one file a second', 1000]
	])('fetches less often while files keep coming (%s), and once more after the last one', async (_, gap) => {
		jest.useFakeTimers();
		const open = openFolder([]);
		await advance(20);
		const files = 60_000 / gap;
		// A minute of indexing. The names come in no order.
		for (let i = 0; i < files; i++) {
			open.create(`file-${String((i * 7) % files).padStart(3, '0')}`);
			await advance(gap - 10);
		}
		expect(open.listed()).toHaveLength(files);
		expect(open.daemon.fetches).toBeLessThanOrEqual(17);
		await advance(5_000);
		expect(open.listed()).toEqual([...open.daemon.names].sort());
		expect(open.daemon.fetches).toBeLessThanOrEqual(18);

		// A file that comes after a quiet time does not wait for as long.
		await advance(5_000);
		const before = open.daemon.fetches;
		open.create('file-0005');
		await advance(400);
		expect(open.daemon.fetches).toBe(before + 1);
		expect(open.listed()!.indexOf('file-0005')).toBe(1);
		open.close();
	}, 30_000);

	it('leaves a pause after a fetch that takes longer than the pause', async () => {
		jest.useFakeTimers();
		const open = openFolder([], {answerMs: 6_000});
		await advance(6_100);
		for (let i = 0; i < 120; i++) {
			open.create(`file-${String((i * 7) % 120).padStart(3, '0')}`);
			await advance(490);
		}
		// Back to back it would be ten in this minute.
		expect(open.daemon.fetches).toBeLessThanOrEqual(8);
		await advance(20_000);
		expect(open.listed()).toEqual([...open.daemon.names].sort());
		open.close();
	}, 30_000);

	it('keeps changes that arrive while an older answer is on its way', async () => {
		jest.useFakeTimers();
		const open = openFolder(['alpha', 'golf'], {held: true});
		await advance(20);
		// The daemon read the folder before both changes.
		open.create('delta');
		open.send({ResourceDeleted: {resource_type: 'file', resource_id: 'golf'}});
		open.daemon.names = ['alpha', 'delta'];
		open.daemon.release();
		await advance(20);
		expect(open.listed()).toEqual(['alpha', 'delta']);

		// The new row was missing in that answer, so the listing is fetched once more.
		await advance(300);
		expect(open.daemon.fetches).toBe(2);
		open.daemon.release();
		await advance(300);
		expect(open.listed()).toEqual(['alpha', 'delta']);
		expect(open.daemon.fetches).toBe(2);
		open.close();
	});

	it('does not run a search again', async () => {
		jest.useFakeTimers();
		const open = openFolder(['alpha'], {overrides: {fetchPage: async () => ({})}});
		await advance(20);
		open.create('beta');
		await advance(1000);
		expect(open.daemon.fetches).toBe(1);
		open.close();
	});

	it('fetches a closed listing when it opens again, and ignores one that is gone', async () => {
		jest.useFakeTimers();
		const open = openFolder(['golf']);
		await advance(20);
		open.create('alpha');
		open.close();
		await advance(400);
		expect(open.daemon.fetches).toBe(1);
		expect(open.queryClient.getQueryState(queryKey)?.isInvalidated).toBe(true);
		expect(() => scheduleOrderRefetch(new QueryClient(), queryKey)).not.toThrow();
	});
});
