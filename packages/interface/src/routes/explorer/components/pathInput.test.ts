import {describe, expect, test} from 'bun:test';

import {resolveTypedPath} from './pathInput';

const cwd = '/home/me/Projects';

describe('resolveTypedPath', () => {
	test('expands ~ to the home folder', () => {
		expect(resolveTypedPath('~', '/home/me', cwd)).toBe('/home/me');
		expect(resolveTypedPath('~/', '/home/me', cwd)).toBe('/home/me');
		expect(resolveTypedPath(' ~/Docs/a b ', '/home/me/', cwd)).toBe('/home/me/Docs/a b');
		expect(resolveTypedPath('~/x', '/', cwd)).toBe('/x');
	});

	test('leaves ~ unresolved without a home folder', () => {
		expect(resolveTypedPath('~/Docs', null, cwd)).toBeNull();
	});

	test('reads names without a leading slash from the folder being shown', () => {
		expect(resolveTypedPath('Downloads', '/home/me', '/home/me')).toBe('/home/me/Downloads');
		expect(resolveTypedPath('src/lib', '/home/me', cwd)).toBe('/home/me/Projects/src/lib');
		expect(resolveTypedPath('~other/x', '/home/me', cwd)).toBe('/home/me/Projects/~other/x');
	});

	test('resolves . and .. segments', () => {
		expect(resolveTypedPath('..', '/home/me', cwd)).toBe('/home/me');
		expect(resolveTypedPath('../../..', '/home/me', cwd)).toBe('/');
		expect(resolveTypedPath('/etc/./ssh/../hosts', null, cwd)).toBe('/etc/hosts');
	});

	test('keeps absolute paths and ignores blank input', () => {
		expect(resolveTypedPath('/tmp/~', '/home/me', cwd)).toBe('/tmp/~');
		expect(resolveTypedPath('   ', '/home/me', cwd)).toBeNull();
	});

	test('keeps Windows drive and network paths absolute', () => {
		const win = 'C:\\Users';
		expect(resolveTypedPath('C:\\Users\\wing\\W2Deep', null, win)).toBe('C:\\Users\\wing\\W2Deep');
		expect(resolveTypedPath('d:/Media/./Films', null, win)).toBe('D:\\Media\\Films');
		expect(resolveTypedPath('C:', null, win)).toBe('C:\\');
		expect(resolveTypedPath('\\\\nas\\share\\docs\\..', null, win)).toBe('\\\\nas\\share');
		expect(resolveTypedPath('\\\\nas\\share\\..\\..', null, win)).toBe('\\\\nas\\share');
	});

	test('joins names typed in a Windows folder with a backslash', () => {
		const win = 'C:\\Users\\wing';
		expect(resolveTypedPath('Documents\\Notes', null, win)).toBe('C:\\Users\\wing\\Documents\\Notes');
		expect(resolveTypedPath('..\\Public', null, win)).toBe('C:\\Users\\Public');
		expect(resolveTypedPath('..\\..\\..\\..', null, win)).toBe('C:\\');
		expect(resolveTypedPath('\\Windows', null, win)).toBe('C:\\Windows');
		expect(resolveTypedPath('~\\Desktop', 'C:\\Users\\wing', win)).toBe('C:\\Users\\wing\\Desktop');
	});
});
