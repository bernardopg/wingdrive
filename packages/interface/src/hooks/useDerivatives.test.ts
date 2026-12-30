import {expect, test} from 'bun:test';
import {everyFormat, fileFixture} from '../__tests__/harness';

const {canMake} = await import('./useDerivatives');

const formats = everyFormat.derivatives;

test('a picture qualifies by its extension and a video by its content', () => {
	const photo = fileFixture({extension: 'HEIC', content_kind: 'image', content_identity: null});
	expect(canMake(formats, 'thumb', photo)).toBe(true);
	expect(canMake(formats, 'gaussian_splat', photo)).toBe(false);
	expect(canMake(formats, 'thumbstrip', photo)).toBe(false);

	const nameless = fileFixture({extension: null, content_kind: 'video', content_identity: null});
	expect(canMake(formats, 'thumb', nameless)).toBe(true);
	expect(canMake(formats, 'proxy', nameless)).toBe(true);

	// The same extension as an MPEG transport stream.
	const code = fileFixture({extension: 'ts', content_kind: 'code', content_identity: null});
	expect(canMake(formats, 'proxy', code)).toBe(false);
});

test('a file above the limit does not qualify', () => {
	const limit = 5 * 1024 ** 3;
	const video = (size: number) =>
		fileFixture({extension: 'mp4', content_kind: 'video', content_identity: null, size});
	expect(canMake(formats, 'proxy', video(limit))).toBe(true);
	expect(canMake(formats, 'proxy', video(limit + 1))).toBe(false);
	expect(canMake(formats, 'thumb', video(limit + 1))).toBe(true);
});

test('nothing is offered that the daemon does not list', () => {
	const photo = fileFixture({extension: 'jpg', content_kind: 'image'});
	expect(canMake(formats, 'ocr', photo)).toBe(false);
	expect(canMake([], 'thumb', photo)).toBe(false);
});
