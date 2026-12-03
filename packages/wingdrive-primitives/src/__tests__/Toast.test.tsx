import {afterEach, describe, expect, it, mock} from 'bun:test';
import {act, cleanup, fireEvent, render, screen, waitFor} from './setup';

import {toast, Toaster} from '../Toast';

afterEach(() => {
	act(() => {
		toast.dismiss();
	});
	cleanup();
});

describe('toast', () => {
	it('renders each typed toast with its title and body', async () => {
		render(<Toaster />);
		act(() => {
			toast.info('Info title');
			toast.success({title: 'Copied', body: '3 files'});
			toast.error((id) => `Failed ${typeof id}`);
			toast.warning('Careful', {className: 'warn'});
			toast('Plain notice');
		});
		expect(await screen.findByText('Info title')).toBeTruthy();
		expect(screen.getByText('Copied')).toBeTruthy();
		expect(screen.getByText('3 files')).toBeTruthy();
		expect(screen.getByText(/^Failed (string|number)$/)).toBeTruthy();
		expect(screen.getByText('Careful')).toBeTruthy();
		expect(screen.getByText('Plain notice')).toBeTruthy();
	});

	it('runs the action and reports how the toast closed', async () => {
		render(<Toaster />);
		const onAction = mock(() => {});
		const onClose = mock((_: {id: string | number; event: string}) => {});
		act(() => {
			toast('Undo delete', {action: {label: 'Undo', onClick: onAction}, onClose});
		});
		fireEvent.click(await screen.findByText('Undo'));
		expect(onAction).toHaveBeenCalledTimes(1);
		expect(onClose.mock.calls[0]![0].event).toBe('on-action');
	});

	it('runs the cancel button, given as an object or as a label', async () => {
		render(<Toaster />);
		const onCancel = mock(() => {});
		const onClose = mock((_: {id: string | number; event: string}) => {});
		act(() => {
			toast('Object cancel', {cancel: {label: 'Stop', onClick: onCancel, className: 'c'}, onClose});
			toast('Label cancel', {cancel: 'Never mind'});
		});
		fireEvent.click(await screen.findByText('Stop'));
		expect(onCancel).toHaveBeenCalledTimes(1);
		expect(onClose.mock.calls[0]![0].event).toBe('on-cancel');
		fireEvent.click(await screen.findByText('Never mind'));
	});

	it('closes from the close button', async () => {
		render(<Toaster />);
		const onDismiss = mock((_: string | number) => {});
		const onClose = mock((_: {id: string | number; event: string}) => {});
		act(() => {
			toast('Dismiss me', {onDismiss, onClose, icon: <span>icon</span>});
		});
		const title = await screen.findByText('Dismiss me');
		const close = title.closest('div')!.parentElement!.querySelector('button')!;
		fireEvent.click(close);
		expect(onDismiss).toHaveBeenCalledTimes(1);
		expect(onClose.mock.calls[0]![0].event).toBe('on-dismiss');
	});

	it('renders custom JSX', async () => {
		render(<Toaster />);
		act(() => {
			toast.custom(() => <div>custom body</div>, {className: 'x'});
		});
		expect(await screen.findByText('custom body')).toBeTruthy();
	});

	it('notifies both close callbacks when a plain toast times out', async () => {
		render(<Toaster />);
		const onAutoClose = mock(() => {});
		const onClose = mock(() => {});
		let id: ReturnType<typeof toast>;
		act(() => {
			id = toast('Temporary', {duration: 100, onAutoClose, onClose});
		});
		expect(await screen.findByText('Temporary')).toBeTruthy();
		await waitFor(() => expect(onAutoClose).toHaveBeenCalledWith(id));
		expect(onClose).toHaveBeenCalledWith({id: id!, event: 'on-auto-close'});
	});

	it('runs a promise factory once and dismisses the success message once', async () => {
		render(<Toaster />);
		const run = mock(() => Promise.resolve());
		const onClose = mock(() => {});
		act(() => {
			toast.promise(run, {loading: 'Saving', success: 'Saved', error: 'Failed', onClose});
		});
		const title = await screen.findByText('Saved');
		expect(run).toHaveBeenCalledTimes(1);
		fireEvent.click(title.closest('div')!.parentElement!.querySelector('button')!);
		expect(onClose).toHaveBeenCalledTimes(1);
		expect(onClose.mock.calls[0]).toEqual([expect.objectContaining({event: 'on-dismiss'})]);
	});

	it('moves a promise toast from loading to success', async () => {
		render(<Toaster />);
		const onAutoClose = mock((_: string | number) => {});
		let resolve!: (n: number) => void;
		const promise = new Promise<number>((r) => {
			resolve = r;
		});
		act(() => {
			toast.promise(promise, {
				loading: 'Copying',
				success: (n: number) => `Copied ${n}`,
				error: 'Failed',
				duration: 10,
				onAutoClose,
			});
		});
		expect(await screen.findByText('Copying')).toBeTruthy();
		await act(async () => {
			resolve(4);
		});
		expect(await screen.findByText('Copied 4')).toBeTruthy();
		// With a 10 ms duration the loading phase can time out too before the promise settles,
		// so the toast may report one or two auto-closes depending on scheduling.
		await waitFor(() => expect(onAutoClose).toHaveBeenCalled());
	});

	it('shows the error message of a rejected promise factory', async () => {
		render(<Toaster />);
		const onClose = mock((_: {id: string | number; event: string}) => {});
		act(() => {
			toast.promise(() => Promise.reject(new Error('disk full')), {
				loading: 'Saving',
				success: 'Saved',
				error: (e: unknown) => `Error: ${(e as Error).message}`,
				showLoader: false,
				duration: 10,
				onClose,
			});
		});
		expect(await screen.findByText('Error: disk full')).toBeTruthy();
		await waitFor(() => expect(onClose.mock.calls.some(([d]) => d.event === 'on-auto-close')).toBe(true));
	});
});
