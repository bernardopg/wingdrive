import {PhysicalPosition, PhysicalSize} from '@tauri-apps/api/window';
import {expect, test} from 'bun:test';
import {restoreBounds} from './geometry';

const position = new PhysicalPosition(-1600, 0);
const size = new PhysicalSize(1600, 1000);
const display = {
	name: 'left',
	scaleFactor: 2,
	position,
	size,
	workArea: {
		position: new PhysicalPosition(-1600, 40),
		size: new PhysicalSize(1600, 960)
	}
};
const saved = {
	display: 'left',
	originX: -1600,
	originY: 0,
	x: 10,
	y: 20,
	width: 600,
	height: 400,
	maximized: true
};
test('rescales relative offsets and keeps maximize state', () => {
	expect(restoreBounds(saved, [display], display)).toEqual({
		x: -1580,
		y: 80,
		width: 1200,
		height: 800,
		maximized: true
	});
});
test('missing screen and invalid bounds', () => {
	expect(
		restoreBounds({...saved, x: 9999, y: -500, width: 4000}, [], display)
	).toMatchObject({x: -1600, y: 40, width: 1600});
	expect(restoreBounds({...saved, width: NaN}, [], display)).toBeNull();
});
