import {describe, expect, test} from 'bun:test';
import {
	breadcrumbsPathBarWidth,
	collapsedPathBarWidth,
	COLLAPSED_MAX_WIDTH,
	EXPANDED_MAX_WIDTH,
	textPathBarWidth
} from './pathBarWidth';

describe('path bar width', () => {
	test('a short folder name sets the collapsed width', () => {
		expect(collapsedPathBarWidth('Pictures')).toBe(8 * 8.5 + 70);
	});

	test('a long folder name stops at the collapsed maximum', () => {
		const name = 'Relatórios trimestrais do departamento financeiro de 2026';
		expect(collapsedPathBarWidth(name)).toBe(COLLAPSED_MAX_WIDTH);
	});

	test('breadcrumbs count the separators and stop at the expanded maximum', () => {
		expect(breadcrumbsPathBarWidth(['C:\\', 'Users'])).toBe(3 * 6.5 + 5 * 6.5 + 16 + 70);
		expect(breadcrumbsPathBarWidth(['x'.repeat(200)])).toBe(EXPANDED_MAX_WIDTH);
		expect(breadcrumbsPathBarWidth([])).toBe(70);
	});

	test('a text field keeps its minimum width', () => {
		expect(textPathBarWidth('', 200)).toBe(200);
		expect(textPathBarWidth('x'.repeat(200))).toBe(EXPANDED_MAX_WIDTH);
	});
});
