import {afterEach, expect, mock, test} from 'bun:test';
import {act, button, byRole, cleanup, click, fakeLayout, fakePlatform, mount, press, waitFor} from '../../../__tests__/harness';
import type {TerminalSession, TerminalSessionOptions} from '../../../contexts/PlatformContext';

let terminal: FakeTerminal;
const fit = mock(() => {});
class FakeTerminal {
	readonly cols = 90;
	readonly rows = 24;
	readonly write = mock((_data: string) => {});
	readonly focus = mock(() => {});
	readonly dispose = mock(() => {});
	readonly loadAddon = mock(() => {});
	readonly open = mock((host: HTMLElement) => {host.textContent = 'Terminal screen';});
	data?: (bytes: string) => void;
	resize?: (size: {cols: number; rows: number}) => void;
	osc?: (value: string) => boolean;
	readonly parser = {
		registerOscHandler: (_code: number, callback: (value: string) => boolean) => {this.osc = callback;}
	};

	constructor() {
		terminal = this;
	}
	onData(callback: FakeTerminal['data']) {this.data = callback;}
	onResize(callback: FakeTerminal['resize']) {this.resize = callback;}
}
mock.module('@xterm/xterm', () => ({Terminal: FakeTerminal}));
mock.module('@xterm/xterm/css/xterm.css', () => ({}));
mock.module('@xterm/addon-fit', () => ({FitAddon: class {fit = fit;}}));

const {default: TerminalPanel} = await import('./TerminalPanel');
const {closeDockedTerminalsExcept, requestTerminalFocus} = await import('./dockedTerminals');
const tabId = 'terminal-tab';
const terminalProps = {
	tabId, folder: '/home/user/Documents', height: 300,
	onHeightChange: mock((_height: number) => {}), onShellFolder: mock((_path: string) => {}),
	onExit: mock((_tab: string) => {}), onHide: mock(() => {})
};
afterEach(() => {
	cleanup();
	closeDockedTerminalsExcept([]);
	for (const fn of [terminalProps.onHeightChange, terminalProps.onShellFolder, terminalProps.onExit, terminalProps.onHide, fit]) {
		fn.mockClear();
	}
});

test('keeps the tab shell across panel mounts and forwards input, size and folder changes', async () => {
	const shell = {
		hostname: 'laptop', write: mock((_bytes: string) => {}), resize: mock(async (_cols: number, _rows: number) => {}),
		follow: mock(async (_folder: string) => true), close: mock(async () => {})
	} satisfies TerminalSession;
	const openTerminalSession = mock(async (_options: TerminalSessionOptions) => shell);
	const platform = fakePlatform({openTerminalSession});
	requestTerminalFocus(tabId);
	const view = await mount(<TerminalPanel {...terminalProps} />, {platform});
	const options = openTerminalSession.mock.calls[0]![0];
	expect(options).toMatchObject({cwd: terminalProps.folder, cols: 90, rows: 24});
	expect(terminal.focus).toHaveBeenCalledTimes(1);
	expect(fit).toHaveBeenCalled();
	await act(async () => {
		options.onOutput('output from shell');
		terminal.data?.('pwd\n');
		terminal.resize?.({cols: 100, rows: 32});
	});
	expect(terminal.write).toHaveBeenCalledWith('output from shell');
	expect(shell.write).toHaveBeenCalledWith('pwd\n');
	expect(shell.resize).toHaveBeenCalledWith(100, 32);

	await view.rerender(<span>Panel hidden</span>);
	expect(view.text()).not.toContain('Terminal screen');
	expect(shell.close).not.toHaveBeenCalled();
	await view.rerender(<TerminalPanel {...terminalProps} folder="/home/user/Archive" />);
	expect(view.text()).toContain('Terminal screen');
	expect(openTerminalSession).toHaveBeenCalledTimes(1);
	expect(shell.follow).toHaveBeenCalledWith('/home/user/Archive');
	expect(terminal.osc?.('file://laptop/home/user/Photos')).toBe(true);
	expect(terminalProps.onShellFolder).toHaveBeenCalledWith('/home/user/Photos');
	await act(async () => options.onExit());
	expect(terminalProps.onExit).toHaveBeenCalledWith(tabId);
	expect(shell.close).toHaveBeenCalledTimes(1);
	expect(terminal.dispose).toHaveBeenCalledTimes(1);
}, 15_000);

test('reports shell startup errors and exposes keyboard and pointer resize controls', async () => {
	const restoreLayout = fakeLayout(1000, 800);
	const homeDir = mock(async () => '/home/user');
	const openTerminalSession = mock(async (_options: TerminalSessionOptions) => {throw new Error('shell missing');});
	try {
		await mount(<TerminalPanel {...terminalProps} folder={null} />, {
			platform: fakePlatform({homeDir, openTerminalSession})
		});
		await waitFor(() => terminal.write.mock.calls.length, 'the terminal startup error');
		expect(terminal.write).toHaveBeenCalledWith(expect.stringContaining('Could not start the shell: Error: shell missing'));
		expect(openTerminalSession.mock.calls[0]?.[0].cwd).toBe('/home/user');
		const resize = byRole('separator', 'Resize terminal');
		expect(resize.getAttribute('aria-valuenow')).toBe('300');
		await press(resize, 'ArrowUp');
		await press(resize, 'ArrowDown');
		expect(terminalProps.onHeightChange.mock.calls).toEqual([[316], [284]]);
		const capture = mock((_pointerId: number) => {});
		resize.setPointerCapture = capture;
		const pointer = (type: string, clientY: number) =>
			resize.dispatchEvent(new PointerEvent(type, {pointerId: 1, clientY, bubbles: true}));
		await act(async () => pointer('pointerdown', 200));
		await act(async () => pointer('pointermove', 160));
		expect(resize.getAttribute('aria-valuenow')).toBe('340');
		await act(async () => pointer('pointerup', 160));
		expect(terminalProps.onHeightChange).toHaveBeenLastCalledWith(340);
		expect(capture).toHaveBeenCalledWith(1);
		await click(button('Hide Terminal Panel'));
		expect(terminalProps.onHide).toHaveBeenCalledTimes(1);
	} finally {
		restoreLayout();
	}
}, 15_000);
