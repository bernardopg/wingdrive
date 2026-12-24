/**
 * WingDrive Light for JavaScript, in the form of `raw-colors.cjs`.
 *
 * The source is `src/css/themes/light.css`. Change a color there first, then here:
 * `apps/mobile/src/theme/palette.test.ts` fails while the two differ.
 */

const rawColors = {
	black: '#000000',
	white: '#ffffff',
	accent: {
		DEFAULT: '#7c3aed',
		faint: '#8b5cf6',
		deep: '#6d28d9',
		ink: '#ffffff',
	},
	link: '#6d28d9',
	ink: {
		DEFAULT: '#1b1236',
		dull: '#554c79',
		faint: '#6a6190',
	},
	symbol: {
		DEFAULT: '#554c79',
		active: '#6d28d9',
	},
	icon: {
		folder: '#7c3aed',
		file: 'original',
		device: '#7c3aed',
	},
	app: {
		DEFAULT: '#ffffff',
		box: '#faf8ff',
		darkBox: '#f7f4fe',
		darkerBox: '#f3effd',
		lightBox: '#ffffff',
		overlay: '#ffffff',
		input: '#ffffff',
		focus: '#f9f7ff',
		line: '#e5def8',
		divider: '#d3c8f0',
		button: '#f6f2ff',
		selected: '#e9e1fe',
		selectedItem: '#f1ebff',
		hover: '#f4f0ff',
		active: '#ddd1fc',
		shade: '#8b82ad',
		frame: '#ffffff',
		slider: '#ebe5fa',
		explorerScrollbar: '#c4b8e6',
	},
	sidebar: {
		DEFAULT: '#f5f1fe',
		box: '#ffffff',
		line: '#ddd4f4',
		ink: '#1b1236',
		inkDull: '#4b4270',
		inkFaint: '#62598a',
		symbol: '#6d28d9',
		divider: '#e8e1fa',
		button: '#ffffff',
		selected: '#e0d5fc',
		shade: '#ffffff',
	},
	menu: {
		DEFAULT: '#ffffff',
		line: '#e9e3fa',
		ink: '#1b1236',
		faint: '#554c79',
		hover: '#ede6fe',
		selected: '#e0d5fc',
		shade: '#000000',
	},
	status: {
		success: '#047857',
		warning: '#92500a',
		error: '#b91c1c',
		info: '#4338ca',
	},
};

module.exports = rawColors;
