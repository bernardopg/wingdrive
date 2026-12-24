/**
 * WingDrive Dark for JavaScript, as `#rrggbb`. The phone app builds its Tailwind palette from this file and uses the
 * values where React Native takes a color and not a class.
 *
 * The source is `src/css/themes/dark.css`. Change a color there first, then here:
 * `apps/mobile/src/theme/palette.test.ts` fails while the two differ.
 * `accent.ink` is `--color-accent-ink`, `sidebar.inkDull` is `--color-sidebar-ink-dull`.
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
	link: '#a78bfa',
	ink: {
		DEFAULT: '#eeebfb',
		dull: '#b5aed4',
		faint: '#9087b3',
	},
	symbol: {
		DEFAULT: '#b5aed4',
		active: '#c4b5fd',
	},
	icon: {
		folder: '#8b5cf6',
		file: '#5b4b94',
		device: '#8b5cf6',
	},
	app: {
		DEFAULT: '#0f0a1f',
		box: '#171030',
		darkBox: '#120c25',
		darkerBox: '#0c0819',
		lightBox: '#3d2f78',
		overlay: '#150f2c',
		input: '#1b1338',
		focus: '#0a0614',
		line: '#292047',
		divider: '#07040e',
		button: '#1f1645',
		selected: '#2a1f57',
		selectedItem: '#1e1640',
		hover: '#1a1235',
		active: '#33266a',
		shade: '#000000',
		frame: '#2e2455',
		slider: '#1f1745',
		explorerScrollbar: '#3a2e6b',
	},
	sidebar: {
		DEFAULT: '#0a0614',
		box: '#171030',
		line: '#292047',
		ink: '#eeebfb',
		inkDull: '#b5aed4',
		inkFaint: '#9087b3',
		symbol: '#a78bfa',
		divider: '#1b1338',
		button: '#1b1338',
		selected: '#2a1f57',
		shade: '#292047',
	},
	menu: {
		DEFAULT: '#120c25',
		line: '#241b40',
		ink: '#eeebfb',
		faint: '#c9c3e3',
		hover: '#2a1f57',
		selected: '#33266a',
		shade: '#000000',
	},
	status: {
		success: '#34d399',
		warning: '#fbbf24',
		error: '#f87171',
		info: '#818cf8',
	},
};

module.exports = rawColors;
