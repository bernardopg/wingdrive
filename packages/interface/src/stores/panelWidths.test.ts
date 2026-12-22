import '../__tests__/harness';
import {describe, expect, test} from 'bun:test';

import {fitPanelWidths, MIN_CONTENT_WIDTH, PANEL_LIMITS} from './panelWidths';

const both = {sidebar: true, inspector: true};

describe('fitPanelWidths', () => {
	test('keeps the chosen widths while the window has room', () => {
		const {widths, max} = fitPanelWidths({sidebar: 300, inspector: 400}, both, 1600);
		expect(widths).toEqual({sidebar: 300, inspector: 400});
		expect(max).toEqual({sidebar: PANEL_LIMITS.sidebar.max, inspector: PANEL_LIMITS.inspector.max});
	});

	test('leaves the folder view its minimum in a smaller window', () => {
		const available = 1000;
		const {widths} = fitPanelWidths({sidebar: 400, inspector: 560}, both, available);
		expect(available - widths.sidebar - widths.inspector).toBe(MIN_CONTENT_WIDTH);
		expect(widths.inspector).toBeGreaterThanOrEqual(PANEL_LIMITS.inspector.min);
	});

	test('draws a hidden panel with no width and gives its room to the other', () => {
		const {widths} = fitPanelWidths({sidebar: 420, inspector: 560}, {sidebar: false, inspector: true}, 920);
		expect(widths).toEqual({sidebar: 0, inspector: 560});
	});

	test('falls back to the default for a width that is not a number', () => {
		const {widths} = fitPanelWidths({sidebar: Number.NaN, inspector: 9999}, both, 3000);
		expect(widths).toEqual({sidebar: PANEL_LIMITS.sidebar.default, inspector: PANEL_LIMITS.inspector.max});
	});
});
