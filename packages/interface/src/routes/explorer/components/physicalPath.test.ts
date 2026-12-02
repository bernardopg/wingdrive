import {describe, expect, test} from 'bun:test';
import {physicalFolderName, physicalPathSegments} from './physicalPath';

describe('physical paths', () => {
	test('a Windows path is named after its last folder', () => {
		expect(physicalFolderName('C:\\Users\\wing\\WingTest')).toBe('WingTest');
		expect(physicalFolderName('C:\\Users\\wing\\WingTest\\')).toBe('WingTest');
		expect(physicalFolderName('C:\\')).toBe('C:\\');
		expect(physicalFolderName('D:')).toBe('D:\\');
	});

	test('a Unix path is named after its last folder', () => {
		expect(physicalFolderName('/home/wing/Pictures')).toBe('Pictures');
		expect(physicalFolderName('/')).toBe('/');
	});

	test('each Windows segment leads to its own folder', () => {
		expect(physicalPathSegments('C:\\Users\\wing')).toEqual([
			{name: 'C:\\', path: 'C:\\'},
			{name: 'Users', path: 'C:\\Users'},
			{name: 'wing', path: 'C:\\Users\\wing'}
		]);
	});

	test('each Unix segment leads to its own folder', () => {
		expect(physicalPathSegments('/home/wing')).toEqual([
			{name: '/', path: '/'},
			{name: 'home', path: '/home'},
			{name: 'wing', path: '/home/wing'}
		]);
	});
});
