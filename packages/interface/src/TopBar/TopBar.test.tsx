import {afterEach, expect, test} from 'bun:test';
import {mount} from '../__tests__/harness';

const {TopBar, TopBarProvider} = await import('.');

const platform = Object.getOwnPropertyDescriptor(navigator, 'platform');
const onPlatform = (value: string) => Object.defineProperty(navigator, 'platform', {configurable: true, value});

afterEach(() => {
	if (platform) Object.defineProperty(navigator, 'platform', platform);
	else Reflect.deleteProperty(navigator, 'platform');
});

async function leftPadding(props: {sidebarWidth: number; holdsWindowButtons?: boolean}) {
	const view = await mount(
		<TopBarProvider>
			<TopBar {...props} />
		</TopBarProvider>
	);
	const bar = view.host.querySelector<HTMLElement>('[data-tauri-drag-region] > [data-tauri-drag-region]');
	const padding = bar?.style.paddingLeft;
	view.unmount();
	return padding;
}

test('leaves room for the macOS window buttons only where they are drawn over the bar', async () => {
	onPlatform('MacIntel');
	expect(await leftPadding({sidebarWidth: 0, holdsWindowButtons: true})).toBe('90px');
	// The sidebar is under the buttons, or the bar belongs to the second pane or to a browser tab.
	expect(await leftPadding({sidebarWidth: 184, holdsWindowButtons: true})).toBe('');
	expect(await leftPadding({sidebarWidth: 0})).toBe('');
});

test('other systems draw the buttons outside the page', async () => {
	onPlatform('Linux x86_64');
	expect(await leftPadding({sidebarWidth: 0, holdsWindowButtons: true})).toBe('');
});
