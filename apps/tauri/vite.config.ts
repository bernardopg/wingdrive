import fs from 'fs';
import path from 'path';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import {defineConfig} from 'vite';
import commonjs from 'vite-plugin-commonjs';

const wingbot = path.resolve(
	import.meta.dirname,
	'../../../wingbot/packages'
);
const hasWingbot = fs.existsSync(path.join(wingbot, 'api-client/src/index.ts'));

export default defineConfig(() => ({
	define: {
		'import.meta.env.VITE_WINGBOT_AVAILABLE': JSON.stringify(
			String(hasWingbot)
		)
	},
	plugins: [react(), tailwindcss(), commonjs()],
	// pdf.js standard fonts and image decoders, bundled for the PDF preview.
	assetsInclude: ['**/*.pfb', '**/*.wasm'],

	resolve: {
		dedupe: ['react', 'react-dom'],
		alias: [
			{
				find: /^react$/,
				replacement: path.resolve(
					import.meta.dirname,
					'./node_modules/react/index.js'
				)
			},
			{
				find: /^react\/jsx-runtime$/,
				replacement: path.resolve(
					import.meta.dirname,
					'./node_modules/react/jsx-runtime.js'
				)
			},
			{
				find: /^react\/jsx-dev-runtime$/,
				replacement: path.resolve(
					import.meta.dirname,
					'./node_modules/react/jsx-dev-runtime.js'
				)
			},
			{
				find: /^react-dom$/,
				replacement: path.resolve(
					import.meta.dirname,
					'./node_modules/react-dom/index.js'
				)
			},
			{
				find: /^react-dom\/client$/,
				replacement: path.resolve(
					import.meta.dirname,
					'./node_modules/react-dom/client.js'
				)
			},
			{
				find: 'openapi-fetch',
				replacement: path.resolve(
					import.meta.dirname,
					'../../packages/interface/node_modules/openapi-fetch/dist/index.mjs'
				)
			},
			// Resolve in-tree sources so a stale committed dist never ships.
			{
				find: /^@wingdrive\/ai$/,
				replacement: path.resolve(
					import.meta.dirname,
					'../../packages/wingdrive-ai/src/index.ts'
				)
			},
			{
				find: /^@wingdrive\/primitives$/,
				replacement: path.resolve(
					import.meta.dirname,
					'../../packages/wingdrive-primitives/src/index.ts'
				)
			},
			// Wingbot lives in a separate private repo. Fall back to a tracked
			// in-tree stub so the desktop app still builds without it; leaving the
			// specifier external produced a bare import the webview cannot resolve.
			{
				find: /^@wingbot\/api-client$/,
				replacement: hasWingbot
					? `${wingbot}/api-client/src`
					: path.resolve(
							import.meta.dirname,
							'./src/stubs/wingbot-api-client.ts'
						)
			},
			{
				find: '@wingdrive/interface',
				replacement: path.resolve(
					import.meta.dirname,
					'../../packages/interface/src'
				)
			},
			{
				find: '@wingdrive/ts-client',
				replacement: path.resolve(
					import.meta.dirname,
					'../../packages/ts-client/src'
				)
			}
		]
	},


	clearScreen: false,
	server: {
		port: 1420,
		strictPort: true,
		fs: {
			allow: [path.resolve(import.meta.dirname, '../../..')]
		},
		watch: {
			ignored: ['**/src-tauri/**']
		}
	},
	envPrefix: ['VITE_', 'TAURI_ENV_*'],
	build: {
		target: ['es2021', 'chrome100', 'safari13'],
		minify: !process.env.TAURI_ENV_DEBUG ? ('oxc' as const) : false,
		sourcemap: !!process.env.TAURI_ENV_DEBUG
	}
}));
