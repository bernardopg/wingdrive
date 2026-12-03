import './setup';
import {QueryClient} from '@tanstack/react-query';
import {describe, expect, it} from 'bun:test';
import type {DirectoryListingInput, Event, WingPath} from '../../generated/types';
import {handleResourceEvent} from '../useNormalizedQuery';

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
