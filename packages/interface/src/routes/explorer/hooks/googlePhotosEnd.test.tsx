import {afterEach, expect, test} from 'bun:test';
import type {IntegrationAccountInfo} from '@wingdrive/ts-client';
import {cleanup, fakeDaemon, fileFixture, mount, run, waitForText, type FakeDaemon} from '../../../__tests__/harness';

const {Toaster} = await import('@wingdrive/primitives');
const {useGooglePhotosUpload} = await import('./useGooglePhotosUpload');

afterEach(cleanup);

const account = {id: 'account-1', email: 'sam@example.com', services: ['photos']} as unknown as IntegrationAccountInfo;

let upload: ReturnType<typeof useGooglePhotosUpload>['uploadTo'];
function Screen() {
	upload = useGooglePhotosUpload().uploadTo;
	return <Toaster />;
}

/** Uploads one photo with a daemon whose job is over in the way that `event` says. */
async function uploaded(event: unknown) {
	const daemon: FakeDaemon = fakeDaemon({
		'query:integrations.accounts.list': [account],
		'query:jobs.info': {id: 'job-1', name: 'google_photos_upload', status: 'completed', progress: 1, created_at: ''},
		'action:integrations.google.photos.upload.input': () => {
			setTimeout(() => daemon.emit(event), 0);
			return {id: 'job-1'};
		}
	});
	await mount(<Screen />, {daemon});
	await run(() => upload(account, [fileFixture({name: 'beach', extension: 'jpg'})]));
}

test('an upload says that it is done', async () => {
	await uploaded({JobCompleted: {job_id: 'job-1', output: {type: 'Custom', data: {transferred: 1, failed: 0}}}});
	await waitForText('Uploaded to Google Photos (sam@example.com)');
});

test('an upload whose result was lost asks to check, and does not say that it is done', async () => {
	await uploaded('Refresh');
	await waitForText('ended, but its result did not arrive');
	expect(document.body.textContent).not.toContain('Uploaded to Google Photos');
});
