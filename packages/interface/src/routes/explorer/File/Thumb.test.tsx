import {afterEach, expect, test} from 'bun:test';
import {act, cleanup, fileFixture, mount} from '../../../__tests__/harness';
const {Thumb} = await import('./Thumb');

afterEach(cleanup);

const thumbnails = () =>
	Array.from(document.querySelectorAll('img')).filter((img) => img.alt === 'clip');

test('a sidecar written after the on-demand render failed still shows', async () => {
	const pending = fileFixture({name: 'clip', extension: 'mp4', content_kind: 'video'});
	const view = await mount(<Thumb file={pending} size={100} />);

	// The desktop host could not render the video on demand.
	const onDemand = thumbnails()[0];
	expect(onDemand?.getAttribute('src')).toContain('/thumb?');
	await act(async () => {
		onDemand!.dispatchEvent(new Event('error'));
	});
	expect(thumbnails()).toHaveLength(0);

	// The thumbnail job wrote a sidecar for the same file.
	const ready = {
		...pending,
		content_identity: {uuid: 'content-1'},
		sidecars: [
			{
				id: 1,
				content_uuid: 'content-1',
				kind: 'thumb',
				variant: 'grid@1x',
				format: 'webp',
				status: 'ready',
				size: 1,
				created_at: '2026-01-01T00:00:00Z',
				updated_at: '2026-01-01T00:00:00Z'
			}
		]
	} as typeof pending;
	await view.rerender(<Thumb file={ready} size={100} />);
	expect(thumbnails()[0]?.getAttribute('src')).toContain('/sidecar/');
});
