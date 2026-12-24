import {act, cleanup, mount} from '../../__tests__/harness';
import {afterEach, beforeEach, describe, expect, test} from 'bun:test';
import {useRef} from 'react';

import {MIN_CONTENT_WIDTH, PANEL_LIMITS, usePanelWidthsStore, usePanePanels, type SidePanel} from '../../stores/panelWidths';
import {PaneContext} from '../TabManager/PaneContext';
import type {PanelLayout} from './usePanelLayout';

const {usePanelLayout} = await import('./usePanelLayout');

let layouts: Record<string, PanelLayout> = {};

function Shell({pane, shows}: {pane: 'primary' | 'secondary'; shows: SidePanel[]}) {
	const ref = useRef<HTMLDivElement>(null);
	layouts[pane] = usePanelLayout(ref, shows.includes('sidebar'), shows.includes('inspector'));
	return <div ref={ref} />;
}

function Split() {
	return (
		<>
			<PaneContext.Provider value={{pane: 'primary', split: true, focused: true}}>
				<Shell pane="primary" shows={['sidebar']} />
			</PaneContext.Provider>
			<PaneContext.Provider value={{pane: 'secondary', split: true, focused: false}}>
				<Shell pane="secondary" shows={['inspector']} />
			</PaneContext.Provider>
		</>
	);
}

function setWindow(width: number) {
	Object.defineProperty(document.documentElement, 'clientWidth', {configurable: true, value: width});
}

const panel = (pane: 'primary' | 'secondary') => usePanePanels.getState()[pane];

beforeEach(() => {
	layouts = {};
	usePanelWidthsStore.setState({widths: {sidebar: 420, inspector: 560}});
});
afterEach(cleanup);

describe('usePanelLayout in the split view', () => {
	test('each pane draws its own panel and both folders keep their room', async () => {
		setWindow(1280);
		await mount(<Split />);
		expect(layouts.primary?.drawn.inspector).toBe(0);
		expect(layouts.secondary?.drawn.sidebar).toBe(0);
		expect(panel('primary').width).toBe(layouts.primary!.drawn.sidebar);
		expect(panel('secondary').width).toBe(layouts.secondary!.drawn.inspector);
		expect(1280 - panel('primary').width - panel('secondary').width).toBeGreaterThanOrEqual(2 * MIN_CONTENT_WIDTH);
	});

	test('a drag in one pane makes room in the other', async () => {
		setWindow(1400);
		await mount(<Split />);
		await act(async () => layouts.primary!.drag('sidebar', PANEL_LIMITS.sidebar.min));
		expect(panel('primary')).toEqual({width: PANEL_LIMITS.sidebar.min, resizing: true});
		expect(panel('secondary').width).toBe(1400 - PANEL_LIMITS.sidebar.min - 2 * MIN_CONTENT_WIDTH);
		await act(async () => layouts.primary!.drag('sidebar', null));
		expect(panel('primary').resizing).toBe(false);
	});

	test('a closed split leaves no width behind', async () => {
		setWindow(1400);
		await mount(<Split />);
		await cleanup();
		expect(panel('primary').width + panel('secondary').width).toBe(0);
	});
});
