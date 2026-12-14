import { GlobalRegistrator } from '@happy-dom/global-registrator';

// Bun's built-in undici lacks the decompression interceptor required by jsdom.
if (!GlobalRegistrator.isRegistered) {
	GlobalRegistrator.register({ url: 'http://localhost/' });
}
