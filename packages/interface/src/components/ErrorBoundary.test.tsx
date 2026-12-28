import {afterEach, expect, mock, test} from 'bun:test';
import {button, cleanup, mount} from '../__tests__/harness';

const {ErrorBoundary} = await import('./ErrorBoundary');

afterEach(cleanup);

test('a crash shows its details in a screen that scrolls', async () => {
	const logged = console.error;
	console.error = mock(() => {});
	try {
		const Broken = () => {
			throw new Error('the reason');
		};
		const view = await mount(
			<ErrorBoundary>
				<Broken />
			</ErrorBoundary>
		);
		expect(view.text()).toContain('the reason');
		expect(button('Reload Application')).toBeTruthy();
		// The window does not scroll, so without this the button can be out of reach.
		expect(view.host.firstElementChild!.className).toContain('overflow-auto');
	} finally {
		console.error = logged;
	}
});
