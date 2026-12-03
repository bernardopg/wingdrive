import {afterEach, beforeEach, expect, mock, test} from 'bun:test';
import {act, button, cleanup, click, fakeLayout, mount, waitFor, waitForText} from '../../__tests__/harness';
import type {PDFDocumentProxy, PDFPageProxy} from 'pdfjs-dist/legacy/build/pdf.mjs';

const cancelRender = mock(() => {});
const destroy = mock(async () => {});
const render = mock((_options: Parameters<PDFPageProxy['render']>[0]) => ({
	cancel: cancelRender,
	promise: Promise.resolve()
}));
const getPage = mock(async (_pageNumber: number) => ({
	getViewport: ({scale}: Parameters<PDFPageProxy['getViewport']>[0]) => ({
		width: 400 * scale,
		height: 600 * scale
	}),
	render
}));
const getDocument = mock((_options: {data: Uint8Array}) => ({
	promise: Promise.resolve({numPages: 2, getPage} satisfies Pick<PDFDocumentProxy, 'numPages'> & {getPage: typeof getPage}),
	destroy
}));

mock.module('pdfjs-dist/legacy/build/pdf.mjs', () => ({getDocument, GlobalWorkerOptions: {}}));
mock.module('pdfjs-dist/legacy/build/pdf.worker.min.mjs?url', () => ({default: '/pdf.worker.mjs'}));

class PageVisibility {
	static pages = new Map<Element, PageVisibility>();

	constructor(private readonly callback: IntersectionObserverCallback) {}

	observe(target: Element) {
		PageVisibility.pages.set(target, this);
	}

	disconnect() {
		for (const [element, observer] of PageVisibility.pages) {
			if (observer === this) PageVisibility.pages.delete(element);
		}
	}

	static set(target: Element, isIntersecting: boolean) {
		const observer = this.pages.get(target)!;
		observer.callback([{target, isIntersecting} as IntersectionObserverEntry], observer as unknown as IntersectionObserver);
	}
}

const realFetch = globalThis.fetch;
const realObserver = globalThis.IntersectionObserver;
const {PdfViewer} = await import('./PdfViewer');
const pdfBytes = new TextEncoder().encode('%PDF-test');
let restoreLayout: () => void;
let unavailable: Set<string>;

beforeEach(() => {
	restoreLayout = fakeLayout(800, 600);
	unavailable = new Set();
	for (const fn of [getDocument, getPage, destroy, render, cancelRender]) fn.mockClear();
	globalThis.IntersectionObserver = PageVisibility as unknown as typeof IntersectionObserver;
	globalThis.fetch = (async (input: RequestInfo | URL) => unavailable.has(String(input))
		? new Response(null, {status: 404})
		: new Response(pdfBytes)) as typeof fetch;
});
afterEach(() => {
	cleanup();
	restoreLayout();
	globalThis.fetch = realFetch;
	globalThis.IntersectionObserver = realObserver;
});

test('draws only visible pages and rerenders them at the chosen zoom', async () => {
	const view = await mount(<PdfViewer src="/report.pdf" />);
	await waitForText('2 pages');
	expect(getDocument).toHaveBeenCalledWith(expect.objectContaining({data: pdfBytes, useWorkerFetch: false}));
	expect(view.host.querySelectorAll('canvas')).toHaveLength(0);
	const [first, second] = [...PageVisibility.pages.keys()];
	await act(async () => PageVisibility.set(second!, true));
	const canvas = await waitFor(() => view.host.querySelector('canvas'), 'the second page canvas');
	expect(getPage).toHaveBeenCalledWith(2);
	expect(render).toHaveBeenCalledWith(expect.objectContaining({canvas}));
	expect(canvas.style.width).toBe('752px');
	expect(first?.querySelector('canvas')).toBeNull();
	await click(button('Zoom in (+)'));
	await waitForText('125%');
	expect(canvas.style.width).toBe('940px');
	await click(button('Zoom out (-)'));
	expect(canvas.style.width).toBe('752px');
	await click(button('Zoom in (+)'));
	await click(button('Reset zoom (0)'));
	expect(canvas.style.width).toBe('752px');

	await act(async () => PageVisibility.set(second!, false));
	expect(view.host.querySelector('canvas')).toBeNull();
	expect(cancelRender).toHaveBeenCalled();
	view.unmount();
	expect(destroy).toHaveBeenCalledTimes(1);
	expect(PageVisibility.pages.size).toBe(0);
}, 15_000);

test('can reopen a document that failed earlier after visiting another document', async () => {
	unavailable.add('/restored.pdf');
	const reportError = console.error;
	const errors = mock(() => {});
	console.error = errors;
	try {
		const view = await mount(<PdfViewer src="/restored.pdf" />);
		await waitForText('This document could not be opened');
		expect(errors).toHaveBeenCalledWith('[PdfViewer] Cannot open document', expect.any(Error));
		await view.rerender(<PdfViewer src="/other.pdf" />);
		await waitForText('2 pages');

		unavailable.delete('/restored.pdf');
		await view.rerender(<PdfViewer src="/restored.pdf" />);
		await waitForText('2 pages');
		expect(view.text()).not.toContain('This document could not be opened');
		expect(getDocument).toHaveBeenCalledTimes(2);
	} finally {
		console.error = reportError;
	}
}, 15_000);
