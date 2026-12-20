import {describe, expect, it} from 'bun:test';
import type {WingPath} from '@wingdrive/ts-client';
import {
	buildSearchInput,
	findLocationRoot,
	searchAvailability,
	SEARCH_PAGE_SIZE,
	searchSortField,
	type SearchRequest
} from './searchQuery';

const path = (p: string, device_slug = 'vm'): WingPath => ({
	Physical: {device_slug, path: p}
});

const base: SearchRequest = {
	query: 'report',
	scope: 'folder',
	currentPath: path('/home/me/docs'),
	locationRoot: path('/home/me'),
	sortBy: 'name',
	sortDirection: 'Asc',
	includeHidden: false,
	filters: {},
	page: 0
};

describe('buildSearchInput', () => {
	it('requests descending relevance without replacing the folder sort', () => {
		const input = buildSearchInput({...base, filters: {byTopic: true}});
		expect(input.mode).toBe('Normal');
		expect(input.sort).toEqual({field: 'Relevance', direction: 'Desc'});
		expect(buildSearchInput(base).sort).toEqual({field: 'Name', direction: 'Asc'});
	});

	it('keeps folder scope and ranks related files by similarity', () => {
		const input = buildSearchInput({...base, filters: {semantic: true}});
		expect(input.mode).toBe('Semantic');
		expect(input.sort).toEqual({field: 'Relevance', direction: 'Desc'});
		expect(input.scope).toEqual(buildSearchInput(base).scope);
	});

	it('searches under the current folder', () => {
		expect(buildSearchInput(base).scope).toEqual({
			Path: {path: path('/home/me/docs')}
		});
	});

	it('searches under the location root for location scope', () => {
		expect(buildSearchInput({...base, scope: 'location'}).scope).toEqual({
			Path: {path: path('/home/me')}
		});
	});

	it('uses the library for library scope', () => {
		expect(buildSearchInput({...base, scope: 'library'}).scope).toBe(
			'Library'
		);
	});

	it('honors the sort direction', () => {
		expect(buildSearchInput({...base, sortDirection: 'Desc'}).sort).toEqual({
			field: 'Name',
			direction: 'Desc'
		});
	});

	it('passes hidden files and content kinds through', () => {
		const input = buildSearchInput({
			...base,
			includeHidden: true,
			filters: {contentTypes: ['image', 'video']}
		});
		expect(input.filters.include_hidden).toBe(true);
		expect(input.filters.content_types).toEqual(['image', 'video']);
	});

	it('maps extension, size and date pills to wire filters', () => {
		const since = '2026-10-09T00:00:00.000Z';
		const {filters} = buildSearchInput({
			...base,
			filters: {
				fileTypes: ['pdf'],
				size: 'small',
				modified: {preset: 'week', since}
			}
		});
		expect(filters.file_types).toEqual(['pdf']);
		expect(filters.size_range).toEqual({min: 1024, max: 1024 ** 2 - 1});
		expect(filters.date_range).toEqual({field: 'ModifiedAt', start: since, end: null});
	});

	it('sends no refinements when no pill is on', () => {
		const {filters} = buildSearchInput(base);
		expect(filters.file_types).toBeNull();
		expect(filters.size_range).toBeNull();
		expect(filters.date_range).toBeNull();
		expect(filters.content_types).toBeNull();
	});

	it('pages with one extra row to detect the next page', () => {
		expect(buildSearchInput({...base, page: 2}).pagination).toEqual({
			limit: SEARCH_PAGE_SIZE + 1,
			offset: 2 * SEARCH_PAGE_SIZE
		});
	});
});

describe('searchSortField', () => {
	it('maps explorer sorts', () => {
		expect(searchSortField('modified')).toBe('ModifiedAt');
		expect(searchSortField('size')).toBe('Size');
		expect(searchSortField('type')).toBe('Relevance');
	});
});

describe('findLocationRoot', () => {
	const locations = [
		{wing_path: path('/home/me')},
		{wing_path: path('/home/me/photos')},
		{wing_path: path('/home/me', 'other')}
	];

	it('picks the deepest containing location', () => {
		expect(findLocationRoot(path('/home/me/photos/2026'), locations)).toEqual(
			path('/home/me/photos')
		);
	});

	it('matches whole path segments only', () => {
		expect(findLocationRoot(path('/home/me/photos2'), locations)).toEqual(
			path('/home/me')
		);
	});

	it('ignores locations on other devices', () => {
		expect(findLocationRoot(path('/srv'), locations)).toBeNull();
	});

	it('accepts the root itself', () => {
		expect(findLocationRoot(path('/home/me'), locations)).toEqual(
			path('/home/me')
		);
	});
	it('matches Windows paths on whole segments', () => {
		const windows = [{wing_path: path('C:\\Users\\me')}, {wing_path: path('D:\\')}];
		expect(findLocationRoot(path('C:\\Users\\me\\docs'), windows)).toEqual(
			path('C:\\Users\\me')
		);
		expect(findLocationRoot(path('C:\\Users\\me'), windows)).toEqual(path('C:\\Users\\me'));
		expect(findLocationRoot(path('C:\\Users\\meg'), windows)).toBeNull();
		expect(findLocationRoot(path('D:\\games'), windows)).toEqual(path('D:\\'));
	});
});


describe('search availability', () => {
	it('distinguishes offline, missing, partial, names and deep text', () => {
		const indexed = {index_mode: 'Deep', is_available: true, scan_state: 'Completed'} as const;
		expect(searchAvailability(undefined)).toBe('unindexed');
		expect(searchAvailability({...indexed, index_mode: 'None'})).toBe('unindexed');
		expect(searchAvailability({...indexed, is_available: false})).toBe('offline');
		expect(searchAvailability({...indexed, scan_state: 'Paused'})).toBe('partial');
		expect(searchAvailability({...indexed, index_mode: 'Shallow'})).toBe('names');
		expect(searchAvailability({...indexed, index_mode: 'Content'})).toBe('names');
		expect(searchAvailability(indexed)).toBe('deep');
	});
});
