import {afterEach, expect, it} from 'bun:test';
import {cleanup, fakeDaemon, mount, waitForText} from '../__tests__/harness';

const {useLibraries} = await import('./useLibraries');

afterEach(cleanup);

function Names() {
	const {data} = useLibraries();
	return <p>{data ? `Libraries: ${data.map((library) => library.name).join(', ')}` : 'Loading'}</p>;
}

it('shows a library that the daemon opens by itself later', async () => {
	const daemon = fakeDaemon({'query:libraries.list': []}, null);
	const page = await mount(<Names />, {daemon});
	await waitForText('Libraries:');
	expect(page.text()).not.toContain('Home');

	// Another process had it. The window keeps the focus, so nothing else asks again.
	daemon.answer('query:libraries.list', [{id: 'library-1', name: 'Home', path: '/libraries/Home.winglibrary'}]);
	daemon.emit({LibraryStatisticsUpdated: {library_id: 'library-1'}});
	daemon.emit({LibraryOpened: {id: 'library-1', name: 'Home', path: '/libraries/Home.winglibrary'}});
	await waitForText('Libraries: Home');
	expect(daemon.callsTo('query:libraries.list')).toHaveLength(2);
});
