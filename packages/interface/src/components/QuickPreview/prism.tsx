import { useIsDarkTheme } from '../../hooks/useTheme';

// @ts-ignore - SCSS imports
import oneDarkCss from './one-dark.css?url';
// @ts-ignore - SCSS imports
import oneLightCss from './one-light.css?url';

export const languageMapping = Object.entries({
	applescript: ['scpt', 'scptd'],
	sh: ['zsh', 'fish'],
	c: ['h'],
	cpp: ['hpp'],
	js: ['mjs'],
	crystal: ['cr'],
	cs: ['csx'],
	makefile: ['make'],
	nim: ['nims'],
	objc: ['m', 'mm'],
	ocaml: ['ml', 'mli', 'mll', 'mly'],
	perl: ['pl'],
	php: ['php', 'php1', 'php2', 'php3', 'php4', 'php5', 'php6', 'phps', 'phpt', 'phtml'],
	powershell: ['ps1', 'psd1', 'psm1'],
	rust: ['rs']
}).reduce<Map<string, string>>((mapping, [id, exts]) => {
	for (const ext of exts) mapping.set(ext, id);
	return mapping;
}, new Map());

/** The syntax colors for the active theme, light or dark. */
export function WithPrismTheme() {
	const isDark = useIsDarkTheme();
	return <link rel="stylesheet" href={isDark ? oneDarkCss : oneLightCss} />;
}
