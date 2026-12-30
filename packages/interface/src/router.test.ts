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
 * Arguments that are not a literal. A function that builds an address has it in a `return` or a `to:`,
 * which the test reads as well; a variable passes on an address that was built elsewhere.
 */
const BUILT_ELSEWHERE = [
	/^targetToUrl\(/,
	/^explorerUrlForDirectory\(/,
	/^statusUrl\(/,
	/^sourceItemLink\(/,
	/^legacyWingbotPath\(/,
	/^protectLink\(/,
	/^link\.to$/,
	/^item\.path$/,
	/^historyStack\[newIndex\]$/,
	/^(to|url|path|route|newTabRoute)$/
];

/** Files whose `return` is a path on the disk, not an address. */
const DISK_PATHS = ['routes/explorer/components/pathInput.ts'];

/** Position after the bracket or quote that closes the one at `open`. */
function closing(source: string, open: number): number {
	const quote = source[open]!;
	const isText = `'"\``.includes(quote);
	for (let at = open + 1; at < source.length; at++) {
		const char = source[at]!;
		if (isText) {
			if (char === '\\') at++;
			else if (char === quote) return at + 1;
			else if (quote === '`' && char === '$' && source[at + 1] === '{') at = closing(source, at + 1) - 1;
		} else if (`'"\`([{`.includes(char)) at = closing(source, at) - 1;
		else if (')]}'.includes(char)) return at + 1;
	}
	return source.length;
}

/** The text of each argument of the call whose `(` is at `open`. */
function argumentsAt(source: string, open: number): string[] {
	const end = closing(source, open) - 1;
	const found: string[] = [];
	let start = open + 1;
	for (let at = start; at < end; at++) {
		if (`'"\`([{`.includes(source[at]!)) at = closing(source, at) - 1;
		else if (source[at] === ',') {
			found.push(source.slice(start, at).trim());
			start = at + 1;
		}
	}
	return [...found, source.slice(start, end).trim()];
}

/** The address in a text or template, or null for any other expression. */
function addressIn(target: string): string | null {
	if (!/^["'`]/.test(target) || closing(target, 0) !== target.length) return null;
	const text = target.slice(1, -1);
	const value = target[0] === '`' ? text.indexOf('${') : -1;
	if (value < 0) return text;
	const before = text.slice(0, value);
	// Any value stands for a part of the path. Behind the path only a query can follow.
	return before.endsWith('/') ? before + 'x' + addressIn('`' + text.slice(closing(text, value + 1)) + '`')! : before;
}

/** Every expression in `source` that says where to go. */
function targets(source: string): string[] {
	const calls = [...source.matchAll(/(?<![\w.])(window\.open|\w+)\(/g)]
		.filter(([, name]) => Object.hasOwn(CALLS, name!))
		.map((call) => argumentsAt(source, call.index + call[0].length - 1)[CALLS[call[1]!]!]);
	const attributes = [...source.matchAll(/\sto=(?:("[^"]*")|\{([^}]*)\})/g)].map((match) => match[1] ?? match[2]!);
	const built = [...source.matchAll(/(?:\breturn|\b(?:path|to):)\s*(?=["'`]\/)/g)].map((match) => {
		const start = match.index + match[0].length;
		return source.slice(start, closing(source, start));
	});
	return [...calls, ...attributes, ...built].filter((target): target is string => !!target);
}

/** The targets of `source` that lead nowhere, or that the test cannot read. */
function broken(source: string): string[] {
	return targets(source).filter((target) => {
		if (/^-?\d+$/.test(target) || BUILT_ELSEWHERE.some((known) => known.test(target))) return false;
		const literal = addressIn(target);
		if (literal === null) return true;
		if (/^https?:/.test(literal)) return false;
		const address = new URL(literal, 'http://app');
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
	expect(broken('return {to: `/sync${query && `?${query}`}`, state};')).toEqual(['`/sync${query && `?${query}`}`']);
	expect(broken('navigate(somewhere)')).toEqual(['somewhere']);
	expect(broken("navigate(-1); navigate('/tag/' + id); navigate(`/tag/${tag.id}?a=${b({})}`)")).toEqual(["'/tag/' + id"]);
});
