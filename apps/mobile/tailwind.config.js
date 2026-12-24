const colors = require('@wingdrive/tokens/raw-colors');

/** Tailwind class names use kebab-case: `app.darkBox` is the color of `bg-app-dark-box`. */
function toKebabKeys(value) {
	if (typeof value === 'string') return value;
	return Object.fromEntries(
		Object.entries(value).map(([key, child]) => [
			// Tailwind needs DEFAULT in upper case
			key === 'DEFAULT' ? key : key.replace(/([a-z])([A-Z])/g, '$1-$2').toLowerCase(),
			toKebabKeys(child),
		])
	);
}

/** @type {import('tailwindcss').Config} */
module.exports = {
	content: ["./src/**/*.{ts,tsx}", "./index.js"],
	theme: {
		extend: {
			// WingDrive Dark, the same colors as the desktop. docs/react/ui/colors.mdx says when to use each one.
			colors: toKebabKeys(colors),
			fontSize: {
				md: "16px",
			},
		},
	},
	plugins: [],
};
