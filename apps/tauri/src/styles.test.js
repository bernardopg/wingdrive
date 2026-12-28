import {join, resolve} from 'node:path';
import {beforeAll, describe, expect, test} from 'bun:test';
import {build} from 'vite';

const app = resolve(import.meta.dir, '..');
const shared = resolve(app, '../../packages/interface/src/styles.css');

/** The style sheets that Vite writes for an app, or for `input` alone with the settings of that app. */
async function styleSheets(root, input) {
	const output = await build({
		root,
		configFile: join(root, 'vite.config.ts'),
		logLevel: 'error',
		build: {write: false, sourcemap: false, ...(input && {rollupOptions: {input}})}
	});
	return [output]
		.flat()
		.flatMap((bundle) => bundle.output)
		.filter((file) => file.fileName.endsWith('.css'))
		.map((file) => String(file.source))
		.join('\n');
}

/** The rules at the top level of a minified style sheet. A rule in braces, such as `@media`, stays whole. */
function rules(css) {
	const found = [];
	let depth = 0;
	let start = 0;
	for (let at = 0; at < css.length; at++) {
		if (css[at] === '{') depth++;
		else if (css[at] === '}' && --depth === 0) {
			found.push(css.slice(start, at + 1).trim());
			start = at + 1;
		}
	}
	return found;
}

describe.each([
	['desktop app', app],
	['browser client', resolve(app, '../web')]
])('the bundle of the %s', (name, root) => {
	let bundle = [];
	let expected = [];
	beforeAll(async () => {
		// The same minifier writes both, so a rule reads the same in the file and in the bundle.
		const [all, file] = await Promise.all([styleSheets(root), styleSheets(root, shared)]);
		bundle = rules(all);
		expected = rules(file);
	}, 120_000);

	test('has every rule of the shared interface styles', () => {
		expect(expected.length).toBeGreaterThan(10);
		expect(expected.filter((rule) => !bundle.includes(rule))).toEqual([]);
	});

	test('draws an empty radio like an empty checkbox, also in a group without a choice', () => {
		const empty = bundle.filter((rule) => /^input:.*\{background-color:var\(--color-app-input\)\}$/.test(rule));
		expect(empty.length).toBeGreaterThan(0);
		// Such a radio matches `:indeterminate`, so only checkboxes may leave that state out.
		for (const rule of empty) {
			expect(rule).toContain('[type=checkbox]:not(:indeterminate)');
			expect(rule).toMatch(/\[type=radio\]\):not\(:checked\)\{/);
		}
	});

	test('hides scrollbars in the browser only', () => {
		const hidden = bundle.some((rule) => /^\*\{[^}]*scrollbar-width:none/.test(rule));
		expect(hidden).toBe(name === 'browser client');
	});
});
