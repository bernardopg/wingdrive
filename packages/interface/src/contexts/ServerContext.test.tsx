import {afterEach, expect, test} from 'bun:test';
import {cleanup, fakePlatform, mount} from '../__tests__/harness';
const {ServerProvider, useServer} = await import('./ServerContext');

afterEach(cleanup);

function Preview({contentUuid, variant}: {contentUuid: string; variant: string}) {
	const {buildSidecarUrl} = useServer();
	const sidecar = {kind: 'ocr', variant, format: 'json', updated_at: '2026-12-29T10:00:00.5Z'};
	return <p>{buildSidecarUrl(contentUuid, sidecar) ?? 'no url'}</p>;
}

const host = (server_token?: string) =>
	fakePlatform({
		getDaemonStatus: async () => ({
			is_running: true,
			socket_path: '',
			server_url: 'http://127.0.0.1:9420',
			server_token,
			started_by_us: false
		})
	});

const show = (variant: string, contentUuid: string, token?: string) =>
	mount(
		<ServerProvider>
			<Preview contentUuid={contentUuid} variant={variant} />
		</ServerProvider>,
		{platform: host(token)}
	);

test('a variant with URL characters stays inside the path', async () => {
	const view = await show('50% #1?', 'content-1', 'session');
	expect(view.host.textContent).toBe(
		'http://127.0.0.1:9420/sidecar/library-1/content-1/ocr/50%25%20%231%3F.json?v=20261229T1000005Z&token=session'
	);
});

test('the web host gets no token, and a file without content gets no URL', async () => {
	const web = await show('default', 'content-1');
	expect(web.host.textContent).toBe(
		'http://127.0.0.1:9420/sidecar/library-1/content-1/ocr/default.json?v=20261229T1000005Z'
	);
	const unidentified = await show('default', '');
	expect(unidentified.host.textContent).toBe('no url');
});
