import {afterEach, describe, expect, it, mock} from 'bun:test';
import {act, cleanup, fireEvent, render, renderHook, screen, waitFor} from './setup';
import {createRef, useEffect} from 'react';
import {useForm} from 'react-hook-form';

import {ErrorMessage, Form, errorStyles, z} from '../forms/Form';
import * as barrel from '../index';
import {JumpToEndButton} from '../JumpToEndButton';
import {Resizable, ResizableHandle, ResizablePanel, useResizableContext} from '../Resizable';
import {VirtualList, type VirtualListHandle} from '../VirtualList';

afterEach(() => {
	cleanup();
	document.body.style.cursor = '';
});

describe('Resizable', () => {
	it('sizes the panel from the position and collapses it to zero', () => {
		const {rerender, container} = render(
			<Resizable initial={200} min={100} max={400}>
				<ResizablePanel>panel</ResizablePanel>
				<ResizableHandle className="handle" />
			</Resizable>,
		);
		expect(screen.getByText('panel').style.width).toBe('200px');
		expect(container.querySelector('.handle')!.getAttribute('role')).toBe('separator');
		rerender(
			<Resizable initial={200} min={100} max={400} collapsed>
				<ResizablePanel>panel</ResizablePanel>
			</Resizable>,
		);
		expect(screen.getByText('panel').style.width).toBe('0px');
	});

	it('sets the resize cursor while dragging and collapses past half the minimum', async () => {
		const onCollapseChange = mock((_: boolean) => {});
		const {container} = render(
			<Resizable initial={100} min={100} max={400} onCollapseChange={onCollapseChange}>
				<ResizablePanel>panel</ResizablePanel>
				<ResizableHandle className="handle" />
			</Resizable>,
		);
		const handle = container.querySelector('.handle')!;
		fireEvent.pointerDown(handle, {clientX: 100});
		await waitFor(() => expect(document.body.style.cursor).toBe('col-resize'));
		// The library drags on pointer events; the collapse check listens to the
		// mouse events browsers send after them. The first move at the minimum
		// size records where collapsing starts.
		fireEvent.mouseMove(document, {clientX: 100});
		fireEvent.mouseMove(document, {clientX: 10});
		expect(onCollapseChange).toHaveBeenCalledWith(true);
		fireEvent.pointerUp(document);
		await waitFor(() => expect(document.body.style.cursor).toBe(''));
	});

	it('expands a collapsed panel when the pointer moves back past half the minimum', async () => {
		const onCollapseChange = mock((_: boolean) => {});
		const {container, rerender} = render(
			<Resizable initial={100} min={100} axis="y" onCollapseChange={onCollapseChange}>
				<ResizableHandle className="handle" />
			</Resizable>,
		);
		fireEvent.pointerDown(container.querySelector('.handle')!, {clientY: 100});
		await waitFor(() => expect(document.body.style.cursor).toBe('row-resize'));
		fireEvent.mouseMove(document, {clientX: 100});
		rerender(
			<Resizable initial={100} min={100} axis="y" collapsed onCollapseChange={onCollapseChange}>
				<ResizableHandle className="handle" />
			</Resizable>,
		);
		fireEvent.mouseMove(document, {clientX: 90});
		expect(onCollapseChange).toHaveBeenCalledWith(false);
		fireEvent.pointerUp(document);
	});

	it('requires a provider', () => {
		const original = console.error;
		console.error = () => {};
		try {
			expect(() => renderHook(() => useResizableContext())).toThrow('ResizableContext.Provider not found!');
		} finally {
			console.error = original;
		}
	});
});

describe('VirtualList and JumpToEndButton', () => {
	const items = Array.from({length: 50}, (_, i) => `row ${i}`);

	it('renders visible rows, and reports each return to the start once', () => {
		const height = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetHeight')!;
		const clientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')!;
		Object.defineProperty(HTMLElement.prototype, 'clientHeight', {configurable: true, get: () => 100});
		Object.defineProperty(HTMLElement.prototype, 'offsetHeight', {
			configurable: true,
			get(this: HTMLElement) {
				return this.hasAttribute('data-index') ? 20 : 100;
			},
		});
		try {
			const onReachStart = mock(() => {});
			const {container} = render(
				<VirtualList
					items={items}
					getItemKey={(i) => items[i]!}
					estimateSize={() => 20}
					renderItem={(item) => <span>{item}</span>}
					onReachStart={onReachStart}
					anchorTo="start"
					overscan={0}
				/>,
			);
			expect(screen.getByText('row 0').parentElement?.dataset.index).toBe('0');
			expect(screen.queryByText('row 20')).toBeNull();
			expect(onReachStart).toHaveBeenCalledTimes(1);

			const viewport = container.firstElementChild as HTMLElement;
			viewport.scrollTop = 400;
			fireEvent.scroll(viewport);
			expect(screen.getByText('row 20').parentElement?.style.transform).toBe('translateY(400px)');
			expect(screen.queryByText('row 0')).toBeNull();
			expect(onReachStart).toHaveBeenCalledTimes(1);

			viewport.scrollTop = 0;
			fireEvent.scroll(viewport);
			expect(onReachStart).toHaveBeenCalledTimes(2);
		} finally {
			Object.defineProperty(HTMLElement.prototype, 'offsetHeight', height);
			Object.defineProperty(HTMLElement.prototype, 'clientHeight', clientHeight);
		}
	});

	it('renders items and exposes scroll helpers through the handle', () => {
		const handle = createRef<VirtualListHandle>();
		const onReachStart = mock(() => {});
		render(
			<div style={{height: 100}}>
				<VirtualList
					items={items}
					getItemKey={(i) => i}
					estimateSize={() => 20}
					renderItem={(item) => <span>{item}</span>}
					handleRef={handle}
					onReachStart={onReachStart}
					scrollEndThreshold={5}
					anchorTo="start"
					className="list"
					innerClassName="inner"
				/>
			</div>,
		);
		expect(handle.current!.virtualizer).toBeTruthy();
		expect(typeof handle.current!.isAtEnd()).toBe('boolean');
		expect(typeof handle.current!.getDistanceFromEnd()).toBe('number');
		act(() => {
			handle.current!.scrollToIndex(10, {align: 'start'});
			handle.current!.scrollToEnd();
			handle.current!.scrollToEnd({behavior: 'auto'});
		});
	});

	it('hides the jump button without a virtualizer and shows it away from the end', async () => {
		const {container} = render(<JumpToEndButton virtualizer={null} />);
		expect(container.innerHTML).toBe('');

		const scrollToEnd = mock((_: {behavior?: ScrollBehavior}) => {});
		const element = document.createElement('div');
		let atEnd = false;
		const virtualizer = {
			scrollElement: element,
			isAtEnd: () => atEnd,
			scrollToEnd,
		} as unknown as Parameters<typeof JumpToEndButton>[0]['virtualizer'];
		render(<JumpToEndButton virtualizer={virtualizer} className="jump" />);
		const button = await screen.findByLabelText('Jump to latest');
		fireEvent.click(button);
		expect(scrollToEnd).toHaveBeenCalledWith({behavior: 'smooth'});
		atEnd = true;
		act(() => {
			element.dispatchEvent(new Event('scroll'));
		});
		expect(screen.queryByLabelText('Jump to latest')).toBeNull();
	});

	it('renders custom content and ignores a virtualizer without a scroll element', () => {
		const virtualizer = {scrollElement: null, isAtEnd: () => false} as unknown as Parameters<
			typeof JumpToEndButton
		>[0]['virtualizer'];
		const {container} = render(
			<JumpToEndButton virtualizer={virtualizer} aria-label="Latest">
				<span>down</span>
			</JumpToEndButton>,
		);
		expect(container.innerHTML).toBe('');
	});
});

describe('Form', () => {
	type Fields = {name: string};

	function NameForm({onSubmit, disabled}: {onSubmit: () => void; disabled?: boolean}) {
		const form = useForm<Fields>({defaultValues: {name: ''}});
		useEffect(() => {
			form.setError('name', {message: 'Name is required'});
		}, [form]);
		return (
			<Form form={form} onSubmit={form.handleSubmit(onSubmit)} disabled={disabled}>
				<input {...form.register('name')} placeholder="name" />
				<ErrorMessage name="name" variant="large" className="err" />
				<button type="submit">send</button>
			</Form>
		);
	}

	it('shows field errors and submits through react-hook-form', async () => {
		const onSubmit = mock(() => {});
		render(<NameForm onSubmit={onSubmit} />);
		expect(await screen.findByText('Name is required')).toBeTruthy();
		fireEvent.click(screen.getByText('send'));
		await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
	});

	it('disables the fieldset', () => {
		render(<NameForm onSubmit={() => {}} disabled />);
		expect((screen.getByPlaceholderText('name').closest('fieldset') as HTMLFieldSetElement).disabled).toBe(true);
	});

	it('leaves the field usable when an error has no message', async () => {
		function FormWithoutMessage() {
			const form = useForm<Fields>();
			useEffect(() => {
				form.setError('name', {type: 'required'});
			}, [form]);
			return (
				<Form form={form}>
					<input {...form.register('name')} aria-label="Name" />
					<ErrorMessage name="name" />
					<output>{form.formState.errors.name?.type}</output>
				</Form>
			);
		}
		const {container} = render(<FormWithoutMessage />);
		expect(await screen.findByText('required')).toBeTruthy();
		expect(container.querySelector('p')).toBeNull();
		const input = screen.getByRole('textbox', {name: 'Name'});
		fireEvent.change(input, {target: {value: 'Photos'}});
		expect(input).toHaveProperty('value', 'Photos');
	});

	it('exposes the error styles and zod', () => {
		expect(errorStyles({variant: 'none'})).not.toContain('w-full');
		expect(z.string().safeParse(1).success).toBe(false);
	});
});

describe('index', () => {
	it('re-exports the public components', () => {
		expect(barrel.Button).toBeTruthy();
		expect(barrel.TopBarButton).toBe(barrel.CircleButton);
		expect(barrel.Dropdown.Root).toBeTruthy();
		expect(barrel.buttonVariants).toBe(barrel.buttonStyles);
	});
});
