import {describe, expect, test} from 'bun:test';
import type {TopBarItem} from './Context';
import {availableWidth, calculateFitting, fitSides} from './useOverflowCalculation';

const item = (id: string, width: number, priority: TopBarItem['priority'] = 'normal') =>
	({id, width, priority}) as TopBarItem;

describe('calculateFitting', () => {
	test('everything fits: nothing overflows', () => {
		const result = calculateFitting([item('a', 40), item('b', 40)], 400);
		expect(result.visible.map((i) => i.id)).toEqual(['a', 'b']);
		expect(result.overflow).toEqual([]);
		expect(result.usedWidth).toBe(96);
	});

	test('high-priority items stay even when nothing else fits', () => {
		const result = calculateFitting([item('h', 200, 'high'), item('n', 40)], 220);
		expect(result.visible.map((i) => i.id)).toEqual(['h']);
		expect(result.overflow.map((i) => i.id)).toEqual(['n']);
	});
});

describe('fitSides', () => {
	test('a left side past its share leaves the right side only the room that is left', () => {
		// 752 px between the sidebar and the Inspector; the left side keeps 380 px of high-priority items.
		const left = [item('toggle', 40, 'high'), item('nav', 70, 'high'), item('path', 246, 'high')];
		const right = Array.from({length: 8}, (_, i) => item(`r${i}`, 40));
		const {left: l, right: r} = fitSides(left, right, [], 752);
		expect(l.usedWidth + r.usedWidth).toBeLessThanOrEqual(752);
		expect(r.overflow.length).toBeGreaterThan(0);
	});
});

describe('availableWidth', () => {
	test('subtracts the paddings and gaps of the bar', () => {
		expect(availableWidth(418)).toBe(370);
		expect(availableWidth(20)).toBe(0);
	});

	test('the space of the macOS window buttons is not room for items', () => {
		expect(availableWidth(418, 90)).toBe(292);
	});
});
