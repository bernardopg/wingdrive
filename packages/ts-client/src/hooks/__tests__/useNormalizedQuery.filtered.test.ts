import './setup';
import {QueryClient} from '@tanstack/react-query';
import {describe, expect, it} from 'bun:test';
import type {DirectoryListingInput, Event, WingPath} from '../../generated/types';
import {filterBatchResources, handleResourceEvent} from '../useNormalizedQuery';

const folder = {Physical: {device_slug: 'workstation', path: '/photos'}};
const physical = (path: string) => ({Physical: {device_slug: 'workstation', path}});
const file = (id: string, path: string) => ({id, name: path.split('/').at(-1)!, wing_path: physical(path)});
const input: DirectoryListingInput = {
	path: folder,
	limit: null,
	include_hidden: false,
	sort_by: 'name',
	folders_first: true
};
const options = {query: 'query:files.directory_listing', input, resourceType: 'file', pathScope: folder};
const listingKey = [options.query, 'library-id', options.input];
type Batch = Extract<Event, {ResourceChangedBatch: unknown}>['ResourceChangedBatch'];
const batch = (resources: Batch['resources'], metadata?: Batch['metadata']): Event => ({
	ResourceChangedBatch: {resource_type: 'file', resources, metadata}
});

describe('useNormalizedQuery filtered collections', () => {
	it('invalidates the query when a matching resource changes', () => {
		const queryClient = new QueryClient();
		const queryKey = ['query:search.files', 'library-id', {favorite: true}];
		queryClient.setQueryData(queryKey, {files: [{id: 'file-id'}]});

		handleResourceEvent(
			{
				ResourceChanged: {
					resource_type: 'file',
					resource: {id: 'file-id', favorite: false},
					metadata: null
				}
			} as Event,
			{
				query: 'search.files',
				input: {favorite: true},
				resourceType: 'file',
				refetchOnResourceChange: true
			},
			queryKey,
			queryClient
		);

		expect(queryClient.getQueryState(queryKey)?.isInvalidated).toBe(true);
	});

	it('removes a file that moved out even when the same batch adds a file to the listing', () => {
		const queryClient = new QueryClient();
		const movedOut = file('a', '/photos/a.jpg');
		const movedIn = file('b', '/photos/b.jpg');
		queryClient.setQueryData(listingKey, {files: [movedOut], has_more: false});
		handleResourceEvent(batch([file('a', '/archive/a.jpg'), movedIn]), options, listingKey, queryClient);
		expect(queryClient.getQueryData(listingKey)).toEqual({files: [movedIn], has_more: false});
	});

	describe('with the same folder on two devices', () => {
		const devices = [
			{id: '0b6c1f4e-2d3a-4c5b-8e7f-9a0b1c2d3e4f', slug: 'workstation', is_current: true},
			{id: 'f1e2d3c4-b5a6-4789-9a0b-c1d2e3f4a5b6', slug: 'home-server', is_current: false},
			{id: '11111111-2222-4333-8444-555555555555', slug: 'phone', is_current: false}
		];
		const [here, server] = devices as [(typeof devices)[0], (typeof devices)[0]];
		const on = (device_slug: string, is_local?: boolean) => ({
			id: `${device_slug}:${is_local}`,
			is_local,
			wing_path: {Physical: {device_slug, path: '/photos/a.jpg'}}
		});
		const kept = (scope: string, files: ReturnType<typeof on>[], known = devices) =>
			[false, true].map((includeDescendants) =>
				filterBatchResources(
					files,
					{...options, pathScope: {Physical: {device_slug: scope, path: '/photos'}}, includeDescendants},
					known
				).map((resource) => resource.id)
			);
		const both = (ids: string[]) => [ids, ids];

		it('keeps each file in the listing of its device, whatever name the paths use', () => {
			const ours = [on('workstation', true), on('local'), on('unknown-device'), on(here.id), on('workstation')];
			const theirs = [on('home-server', false), on(server.id), on('home-server')];
			const others = [on('phone', false)];
			for (const scope of ['workstation', 'local', 'unknown-device', here.id]) {
				expect(kept(scope, [...ours, ...theirs, ...others])).toEqual(both(ours.map(({id}) => id)));
			}
			for (const scope of ['home-server', server.id]) {
				expect(kept(scope, [...ours, ...theirs, ...others])).toEqual(both(theirs.map(({id}) => id)));
			}
		});

		it('drops no file it cannot place', () => {
			const files = [on('workstation', true), on('home-server', false)];
			const all = both(files.map(({id}) => id));
			// The name the folder's device had before it was renamed, as a restored tab holds it.
			expect(kept('old-name', files)).toEqual(all);
			// Without the list of devices only `local` and the daemon's own word are certain.
			expect(kept('workstation', [on('workstation'), on('renamed')], [])).toEqual(
				both([on('workstation').id, on('renamed').id])
			);
			expect(kept('local', files, [])).toEqual(both([on('workstation', true).id]));
			// The daemon and the list disagree about whose name it is.
			expect(kept('local', [on('workstation', false)])).toEqual(both([on('workstation', false).id]));
		});

		it('reads the devices from the cache when an event arrives', () => {
			const queryClient = new QueryClient();
			queryClient.setQueryData(listingKey, []);
			const apply = (resource: object) =>
				handleResourceEvent(
					{ResourceChanged: {resource_type: 'file', resource}},
					options,
					listingKey,
					queryClient
				);
			queryClient.setQueryData(['query:devices.list', 'library-id', {include_offline: true}], devices);
			apply(on('home-server', false));
			expect(queryClient.getQueryData(listingKey)).toEqual([]);
			apply(on('workstation', true));
			expect(queryClient.getQueryData<{id: string}[]>(listingKey)?.map(({id}) => id)).toEqual([
				'workstation:true'
			]);
		});

		it('leaves a tagged file of another device where it was', () => {
			const queryClient = new QueryClient();
			const beach = {...on('home-server', false), id: 'beach', tags: [] as string[]};
			const scope = {Physical: {device_slug: 'home-server', path: '/photos'}};
			queryClient.setQueryData(listingKey, {files: [beach], has_more: false});
			queryClient.setQueryData(['query:devices.list', 'library-id', {}], devices);
			handleResourceEvent(
				batch([{...beach, tags: ['summer']}], {
					no_merge_fields: ['wing_path'],
					alternate_ids: [],
					affected_paths: [scope]
				}),
				{...options, pathScope: scope},
				listingKey,
				queryClient
			);
			expect(queryClient.getQueryData(listingKey)).toEqual({
				files: [{...beach, tags: ['summer']}],
				has_more: false
			});
		});
	});

	it('dispatches changes, batches, deletes and refreshes to an active cache', () => {
		const queryClient = new QueryClient();
		const first = file('a', '/photos/a.jpg');
		const second = file('b', '/photos/b.jpg');
		const renamed = file('b', '/photos/renamed.jpg');
		queryClient.setQueryData(listingKey, [first]);
		const apply = (event: Event) => handleResourceEvent(event, options, listingKey, queryClient);

		apply(batch([second]));
		expect(queryClient.getQueryData(listingKey)).toEqual([first, second]);
		apply({ResourceChanged: {resource_type: 'file', resource: renamed}});
		expect(queryClient.getQueryData(listingKey)).toEqual([first, renamed]);
		apply({ResourceDeleted: {resource_type: 'file', resource_id: 'a'}});
		expect(queryClient.getQueryData(listingKey)).toEqual([renamed]);
		apply(batch({id: 'invalid-batch'}));
		apply({ResourceChanged: {resource_type: 'device', resource: {id: 'peer'}}});
		apply({ResourceDeleted: {resource_type: 'device', resource_id: 'b'}});
		expect(queryClient.getQueryData(listingKey)).toEqual([renamed]);
		apply('Refresh');
		expect(queryClient.getQueryState(listingKey)?.isInvalidated).toBe(true);
	});

	it.each(['array', 'wrapped'] as const)('reconciles an indexed content ID with its physical entry (%s)', (shape) => {
		const queryClient = new QueryClient();
		const first = file('temporary', '/photos/a.jpg');
		const untouched = file('stable', '/photos/stable.jpg');
		const indexed = {
			id: 'persistent',
			wing_path: {Content: {content_id: 'photo-content'}} satisfies WingPath,
			alternate_paths: [first.wing_path],
		};
		const cache = (files: unknown[]) => shape === 'array' ? files : {files, has_more: true};
		const initial = {...options, pathScope: undefined};
		queryClient.setQueryData(listingKey, cache([first, untouched]));

		handleResourceEvent(batch([indexed, {
			id: 'unrelated',
			wing_path: {Content: {content_id: 'other-content'}},
		}], {no_merge_fields: ['wing_path'], alternate_ids: []}), initial, listingKey, queryClient);

		expect(queryClient.getQueryData(listingKey)).toEqual(cache([{...first, ...indexed}, untouched]));
	});
});

describe('a recursive scope', () => {
	const recursive = {...options, includeDescendants: true};
	const kept = (scope: WingPath, paths: WingPath[], includeDescendants = true) =>
		filterBatchResources(
			paths.map((wing_path, index) => ({id: `${index}`, wing_path})),
			{...recursive, pathScope: scope, includeDescendants}
		).map(({id}) => Number(id));

	it('keeps the files below the folder out of a batch that has others', () => {
		// The daemon sends the whole batch when one of its files is in scope.
		expect(
			kept(folder, [
				physical('/photos/a.jpg'),
				physical('/photos/2026/trip/b.jpg'),
				physical('/server.log'),
				physical('/photos-old/c.jpg'),
				physical('/photos')
			])
		).toEqual([0, 1]);
		expect(kept(physical('/'), [physical('/a.jpg'), physical('/photos/b.jpg')])).toEqual([0, 1]);
		expect(
			kept(physical('C:\\Users\\Me\\'), [
				physical('c:\\users\\me\\Photos\\a.jpg'),
				physical('C:\\Users\\Meg\\b.jpg')
			])
		).toEqual([0]);
	});

	it('compares a cloud folder inside its own account', () => {
		const cloud = (path: string, identifier = 'bucket'): WingPath => ({Cloud: {service: 's3', identifier, path}});
		const files = [cloud('docs/a.jpg'), cloud('docs/2026/b.jpg'), cloud('docs-old/c.jpg'), cloud('docs/a.jpg', 'other'), physical('/docs/a.jpg')];
		expect(kept(cloud('docs/'), files)).toEqual([0, 1]);
		expect(kept(cloud('docs'), files, false)).toEqual([0]);
		expect(kept(cloud(''), [cloud('top.jpg'), cloud('docs/a.jpg')], false)).toEqual([0]);
	});

	it('places a file by its own path and a content address by its copies', () => {
		const copy = {id: 'copy', wing_path: physical('/backup/a.jpg'), alternate_paths: [physical('/photos/a.jpg')]};
		const content = {
			id: 'content',
			wing_path: {Content: {content_id: 'photo'}},
			alternate_paths: [physical('/backup/b.jpg'), physical('/photos/b.jpg')]
		};
		expect(filterBatchResources([copy, content], recursive)).toEqual([content]);
		expect(filterBatchResources([copy, content], options)).toEqual([content]);
		expect(filterBatchResources([{id: 'nowhere'}], recursive)).toEqual([]);
	});

	it.each([
		['ResourceChanged', (resource: Batch['resources']): Event => ({ResourceChanged: {resource_type: 'file', resource}})],
		['ResourceChangedBatch', (resource: Batch['resources']): Event => batch([file('b', '/photos/new/b.jpg'), resource])]
	] as const)('leaves a file of another folder out of the listing (%s)', (kind, eventFor) => {
		const queryClient = new QueryClient();
		const first = file('a', '/photos/a.jpg');
		const added = kind === 'ResourceChangedBatch' ? [file('b', '/photos/new/b.jpg')] : [];
		queryClient.setQueryData(listingKey, {files: [first]});
		handleResourceEvent(eventFor(file('log', '/server.log')), recursive, listingKey, queryClient);
		expect(queryClient.getQueryData(listingKey)).toEqual({files: [first, ...added]});

		// The same file is dropped when it moves out.
		handleResourceEvent({ResourceChanged: {resource_type: 'file', resource: file('a', '/a.jpg')}}, recursive, listingKey, queryClient);
		expect(queryClient.getQueryData(listingKey)).toEqual({files: added});
	});
});
