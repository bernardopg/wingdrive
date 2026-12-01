import {expect, test} from 'bun:test';
import type {Sidecar} from '@wingdrive/ts-client';
import {largestThumbnail, thumbnailFor, thumbnailPixels} from './thumbnailVariant';

const sidecar = (variant: string, kind = 'thumb'): Sidecar => ({
	id: 1,
	content_uuid: 'content-1',
	kind,
	variant,
	format: 'webp',
	status: 'ready',
	size: 1,
	created_at: '2026-01-01T00:00:00Z',
	updated_at: '2026-01-01T00:00:00Z'
});

test('the number in a variant name is a scale factor of its family', () => {
	expect(thumbnailPixels('icon@1x')).toBe(128);
	expect(thumbnailPixels('grid@1x')).toBe(256);
	expect(thumbnailPixels('grid@2x')).toBe(512);
	expect(thumbnailPixels('detail@1x')).toBe(1024);
	expect(thumbnailPixels('detail@2x')).toBe(2048);
});

test('an unknown variant reads its own number, or sorts last without one', () => {
	expect(thumbnailPixels('1080p')).toBe(1080);
	expect(thumbnailPixels('poster@2x')).toBe(2);
	expect(thumbnailPixels('default')).toBe(0);
});

test('the largest thumbnail is the detail image, not the one with the highest scale', () => {
	const sidecars = [sidecar('grid@2x'), sidecar('detail@1x'), sidecar('grid@1x'), sidecar('default', 'ocr')];
	expect(largestThumbnail(sidecars)?.variant).toBe('detail@1x');
	expect(largestThumbnail([sidecar('default', 'ocr')])).toBeNull();
	expect(largestThumbnail(null)).toBeNull();
});

test('a view gets the smallest thumbnail that covers it, whatever the sidecar order', () => {
	const sidecars = [sidecar('detail@1x'), sidecar('grid@2x'), sidecar('icon@1x'), sidecar('grid@1x')];
	expect(thumbnailFor(sidecars, 20)?.variant).toBe('icon@1x');
	expect(thumbnailFor(sidecars, 120)?.variant).toBe('icon@1x');
	expect(thumbnailFor(sidecars, 200)?.variant).toBe('grid@1x');
	expect(thumbnailFor(sidecars, 400)?.variant).toBe('grid@2x');
	expect(thumbnailFor(sidecars, 800)?.variant).toBe('detail@1x');
	expect(thumbnailFor([...sidecars].reverse(), 200)?.variant).toBe('grid@1x');
});

test('a view larger than every thumbnail gets the largest one', () => {
	expect(thumbnailFor([sidecar('grid@1x'), sidecar('grid@2x')], 4000)?.variant).toBe('grid@2x');
	expect(thumbnailFor([], 100)).toBeNull();
});
