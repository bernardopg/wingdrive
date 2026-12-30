import {expect, test} from 'bun:test';
import path from 'node:path';
import {matchRoutes} from 'react-router';
// Sets up the document that the route components need when they load.
import './__tests__/harness';

const {explorerRoutes} = await import('./router');

/** Calls that take an address of the app, with the position of that argument. */
const CALLS: Record<string, number> = {
	navigate: 0,
	routerNavigate: 0,
	openInNewTab: 0,
	createTab: 1,
	'window.open': 0
};

/** Pages that the apps show in a window or browser tab of their own, outside of the router. */
const OWN_WINDOW = [/^\/settings\/\w+$/, /^\/wingdrop$/];

/**
 * Arguments that are not a literal. A function that builds an address has it in a `return`, which
 * the test reads as well; a variable passes on an address that was built elsewhere.
 */
const BUILT_ELSEWHERE = [
	/^targetToUrl\(/,
	/^explorerUrlForDirectory\(/,
	/^statusUrl\(/,
	/^sourceItemLink\(/,
	/^legacyWingbotPath\(/,
	/^item\.path$/,
	/^historyStack\[newIndex\]$/,
	/^(to|url|path|route|newTabRoute)$/
];

/** Files whose `return` or `path:` is a path on the disk, not an address. */
const DISK_PATHS = ['routes/explorer/components/pathInput.ts'];

/** The text of each argument of the call whose `(` is at `open`. */
function argumentsAt(source: string, open: number): string[] {
	const found: string[] = [];
	let depth = 0;
	let quote = '';
	let start = open + 1;
	for (let at = open; at < source.length; at++) {
		const char = source[at]!;
		if (quote) {
			if (char === '\\') at++;
			else if (char === quote) quote = '';
		} else if (`'"\``.includes(char)) quote = char;
		else if ('([{'.includes(char)) depth++;
		else if (')]}'.includes(char)) {
			if (--depth === 0) return [...found, source.slice(start, at).trim()];
		} else if (char === ',' && depth === 1) {
			found.push(source.slice(start, at).trim());
			start = at + 1;
		}
	}
	return found;
}

/** Every expression in `source` that says where to go. */
function targets(source: string): string[] {
	const calls = [...source.matchAll(/(?<![\w.])(window\.open|\w+)\(/g)]
		.filter(([, name]) => Object.hasOwn(CALLS, name!))
		.map((call) => argumentsAt(source, call.index + call[0].length - 1)[CALLS[call[1]!]!]);
	const attributes = [...source.matchAll(/\sto=(?:("[^"]*")|\{([^}]*)\})/g)].map((match) => match[1] ?? match[2]!);
	const built = [...source.matchAll(/(?:\breturn|\bpath:)\s*(["'`])(\/.*?)\1/g)].map((match) => match[1] + match[2]! + match[1]);
	return [...calls, ...attributes, ...built].filter((target): target is string => !!target);
}

/** The targets of `source` that lead nowhere, or that the test cannot read. */
function broken(source: string): string[] {
	return targets(source).filter((target) => {
		if (/^-?\d+$/.test(target) || BUILT_ELSEWHERE.some((known) => known.test(target))) return false;
		const literal = /^(["'`])(.*)\1$/s.exec(target)?.[2];
		if (literal === undefined) return true;
		if (/^https?:/.test(literal)) return false;
		// Any value stands for the parts that are filled in at run time.
		const address = new URL(literal.replace(/\$\{[^}]*\}+/g, 'x'), 'http://app');
		return !OWN_WINDOW.some((page) => page.test(address.pathname)) && !matchRoutes(explorerRoutes, address);
	});
}

test('every button, menu item and link leads to a page that exists', async () => {
	const lost: string[] = [];
	let read = 0;
	for await (const file of new Bun.Glob('**/*.{ts,tsx}').scan(import.meta.dir)) {
		const name = file.replaceAll(path.sep, '/');
		if (/(^|\/)__\w+__\/|\.test\.tsx?$/.test(name) || DISK_PATHS.includes(name)) continue;
		const source = await Bun.file(path.join(import.meta.dir, file)).text();
		read += targets(source).length;
		lost.push(...broken(source).map((target) => `${name}: ${target}`));
	}
	expect(lost).toEqual([]);
	expect(read).toBeGreaterThan(50);
});

test('finds an address without a page in each way to go somewhere', () => {
	expect(broken(`onClick={() => navigate('/sync')}`)).toEqual([`'/sync'`]);
	expect(broken(`createTab(t('a', {b: 1}), "/sync")`)).toEqual([`"/sync"`]);
	expect(broken('<Link to="/sync">')).toEqual(['"/sync"']);
	expect(broken('return `/sync/${id}`;')).toEqual(['`/sync/${id}`']);
	expect(broken('navigate(somewhere)')).toEqual(['somewhere']);
	expect(broken("navigate(-1); navigate('/tag/' + id); navigate(`/tag/${tag.id}?a=${b({})}`)")).toEqual(["'/tag/' + id"]);
});
