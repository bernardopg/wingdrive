import {afterEach, expect, test} from 'bun:test';
import {act, button, byText, cleanup, click, press, waitForText} from '../../__tests__/harness';
import {mountExplorer} from '../../__tests__/explorerHarness';

const {ViewSettings} = await import('./ViewSettings');
afterEach(cleanup);

function input(label: string) {
	const control = (byText(label) as HTMLLabelElement).control;
	expect(control).toBeInstanceOf(HTMLInputElement);
	return control as HTMLInputElement;
}

async function slide(label: string, value: string) {
	const control = input(label);
	const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
	await act(async () => {
		setValue.call(control, value);
		control.dispatchEvent(new Event('input', {bubbles: true}));
	});
}

test('applies the view-dependent sliders and restores focus when dismissed by Escape', async () => {
	const view = await mountExplorer(<ViewSettings totalFileCount={120} />);
	const trigger = button('View Settings');
	await click(trigger);
	await waitForText('Grid Size');
	await slide('Grid Size', '240');
	await slide('Gap Size', '12');
	expect(view.handles().explorer.viewSettings).toMatchObject({gridSize: 240, gapSize: 12});

	await view.run(({explorer}) => explorer.setViewMode('media'));
	await slide('Thumbnail Size', '200');
	expect(view.handles().explorer.viewSettings.gridSize).toBe(200);
	await view.run(({explorer}) => explorer.setViewMode('column'));
	await slide('Column Width', '304');
	expect(view.handles().explorer.viewSettings.columnWidth).toBe(304);
	await view.run(({explorer}) => explorer.setViewMode('size'));
	await slide('Items Shown', '80');
	expect(view.handles().explorer.viewSettings.sizeViewItemLimit).toBe(80);
	expect(view.text()).toContain('80 / 120');

	await act(async () => input('Items Shown').focus());
	await press(document.activeElement!, 'Escape');
	expect(document.activeElement).toBe(trigger);
	expect(view.text()).not.toContain('Items Shown');
}, 15_000);

test('links the Portuguese labels to their switches and reports the selected values', async () => {
	const view = await mountExplorer(<ViewSettings />, {language: 'pt'});
	await click(button('Configurações de visualização'));
	const toggles = {
		'Mostrar tamanho dos arquivos': 'showFileSize',
		'Calcular tamanhos das pastas': 'calculateFolderSizes',
		'Pastas primeiro': 'foldersFirst',
		'Mostrar em grupos': 'groupItems',
		'Mostrar arquivos ocultos': 'showHiddenFiles'
	} as const;
	for (const [name, setting] of Object.entries(toggles)) {
		const label = byText(name) as HTMLLabelElement;
		const control = label.control;
		expect(control?.getAttribute('role')).toBe('switch');
		const before = view.handles().explorer.viewSettings[setting];
		expect(control?.getAttribute('aria-checked')).toBe(String(before));
		await click(control!);
		expect(view.handles().explorer.viewSettings[setting]).toBe(!before);
		expect(control?.getAttribute('aria-checked')).toBe(String(!before));
	}
	await click(document.body);
	expect(view.text()).not.toContain('Mostrar arquivos ocultos');
}, 15_000);
