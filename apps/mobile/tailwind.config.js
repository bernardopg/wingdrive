const colors = require('@wingdrive/tokens/raw-colors');

/**
 * Tailwind class names use kebab-case: `app.darkBox` is the color of `bg-app-dark-box`.
 * Each color is a variable that `src/theme/AppTheme.tsx` sets, so a class follows the theme while the app runs.
 */
function toVariables(value, prefix = '') {
	return Object.fromEntries(
		Object.entries(value).map(([key, child]) => {
			if (key === 'black' || key === 'white') return [key, child];
			const name = key.replace(/([a-z])([A-Z])/g, '$1-$2').toLowerCase();
			// Tailwind needs DEFAULT in upper case
			const token = key === 'DEFAULT' ? prefix : `${prefix && `${prefix}-`}${name}`;
			return [key === 'DEFAULT' ? key : name, typeof child === 'string' ? `var(--wing-${token})` : toVariables(child, token)];
		})
	);
}

/** @type {import('tailwindcss').Config} */
module.exports = {
	content: ["./src/**/*.{ts,tsx}", "./index.js"],
	theme: {
		extend: {
			// The same colors as the desktop. docs/react/ui/colors.mdx says when to use each one.
			colors: toVariables(colors),
			fontSize: {
				md: "16px",
			},
		},
	},
	plugins: [],
};
