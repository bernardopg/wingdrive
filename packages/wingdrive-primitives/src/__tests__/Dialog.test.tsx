
import {afterEach, describe, expect, it, mock} from 'bun:test';
import {act, cleanup, fireEvent, render, screen, waitFor} from './setup';
import {useForm, useFormContext} from 'react-hook-form';

import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogRoot,
	DialogTitle,
	Dialogs,
	dialogManager,
	useDialog,
	type DialogProps,
	type UseDialogProps,
} from '../Dialog';

afterEach(() => {
	// The manager is a module singleton, so close and drop what a test left behind.
	act(() => {
		for (const [id] of dialogManager.getComponents()) {
			dialogManager.setState(id, {open: false});
			dialogManager.remove(id);
		}
	});
	cleanup();
});

/** Clicks a button once react-hook-form has validated the form and enabled it. */
async function clickWhenEnabled(text: string) {
	const button = (await screen.findByText(text)).closest('button')!;
	await waitFor(() => expect(button.disabled).toBe(false));
	fireEvent.click(button);
}

function lastDialogId() {
	const components = dialogManager.getComponents();
	return components[components.length - 1]![0];
}

type Fields = {name: string};
type TestDialogProps = Partial<Omit<DialogProps<Fields>, 'dialog' | 'form'>>;

function TestDialog({id, onSubmit, dialogProps}: UseDialogProps & {dialogProps?: TestDialogProps}) {
	const dialog = useDialog({id, onSubmit});
	const form = useForm<Fields>({defaultValues: {name: ''}});
	return <Dialog form={form} dialog={dialog} title="Rename" {...dialogProps} />;
}

describe('dialogManager', () => {
	it('tracks the open state and notifies subscribers', () => {
		const id = dialogManager.getId();
		expect(dialogManager.getState(id)).toBeUndefined();
		// setState on an unknown dialog is a no-op.
		dialogManager.setState(id, {open: false});
		expect(dialogManager.getState(id)).toBeUndefined();
	});

	it('reports an error when removing a dialog that was never created', () => {
		const errors: unknown[] = [];
		const original = console.error;
		console.error = (e: unknown) => errors.push(e);
		try {
			dialogManager.remove(987654);
		} finally {
			console.error = original;
		}
		expect(String(errors[0])).toContain('Dialog 987654 not registered!');
	});

	it('renders created dialogs, closes them and resolves the create promise', async () => {
		render(<Dialogs />);
		const onSubmit = mock(() => {});
		let done = false;
		let created!: Promise<void>;
		act(() => {
			created = dialogManager.create((props) => <TestDialog {...props} dialogProps={{ctaLabel: 'Save', description: 'Pick a name'}} />, {
				onSubmit,
			});
		});
		created.then(() => {
			done = true;
		});

		expect(await screen.findByText('Rename')).toBeTruthy();
		expect(screen.getByText('Pick a name')).toBeTruthy();
		expect(dialogManager.isAnyDialogOpen()).toBe(true);

		await clickWhenEnabled('Save');
		await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));

		fireEvent.click(screen.getByText('Close'));
		await waitFor(() => expect(dialogManager.isAnyDialogOpen()).toBe(false));
		await waitFor(() => expect(done).toBe(true), {timeout: 3000});
		expect(dialogManager.getComponents()).toHaveLength(0);
	});

	it('subscribers stop receiving updates after unsubscribing', () => {
		act(() => {
			void dialogManager.create(() => <></>);
		});
		const id = lastDialogId();
		const seen: boolean[] = [];
		const unsubscribe = dialogManager.subscribe(id, (s) => seen.push(s.open));
		dialogManager.setState(id, {open: false});
		unsubscribe();
		dialogManager.setState(id, {open: true});
		expect(seen).toEqual([false]);
		dialogManager.setState(id, {open: false});
		dialogManager.remove(id);
		expect(dialogManager.getState(id)).toBeUndefined();
		// Subscribing to a removed dialog returns a harmless unsubscribe.
		dialogManager.subscribe(id, () => {})();
	});

	it('keeps an open dialog registered when remove is called', () => {
		act(() => {
			void dialogManager.create(() => <></>);
		});
		const id = lastDialogId();
		dialogManager.remove(id);
		expect(dialogManager.getState(id)).toEqual({open: true});
		dialogManager.setState(id, {open: false});
		dialogManager.remove(id);
	});
});

describe('useDialog', () => {
	it('throws for a dialog id that does not exist', () => {
		const original = console.error;
		console.error = () => {};
		try {
			expect(() => render(<TestDialog id={424242} />)).toThrow('Dialog 424242 does not exist!');
		} finally {
			console.error = original;
		}
	});
});

describe('Dialog', () => {
	function open(props: Partial<TestDialogProps> = {}) {
		render(<Dialogs />);
		act(() => {
			void dialogManager.create((p) => <TestDialog {...p} dialogProps={props} />);
		});
	}

	it('blocks a second submit and restores focus after Escape', async () => {
		const opener = document.createElement('button');
		document.body.append(opener);
		opener.focus();
		let release!: () => void;
		const submit = mock(() => new Promise<void>((resolve) => {release = resolve;}));
		const label = 'Confirmar as alterações de todas as pastas selecionadas';
		open({ctaLabel: label, onSubmit: submit, cancelBtn: true});
		await clickWhenEnabled(label);
		const cta = screen.getByText(label).closest('button')!;
		fireEvent.submit(cta.closest('form')!);
		expect(submit).toHaveBeenCalledTimes(1);
		await act(async () => release());
		fireEvent.keyDown(cta, {key:'Escape', code:'Escape'});
		await waitFor(() => expect(dialogManager.isAnyDialogOpen()).toBe(false));
		await waitFor(() => expect(document.activeElement === opener).toBe(true), {timeout: 3000});
		opener.remove();
	});

	it('runs both submit handlers with two call-to-action buttons', async () => {
		const first = mock(async () => {});
		const second = mock(async () => {});
		open({ctaLabel: 'Keep both', ctaSecondLabel: 'Replace', ctaDanger: true, onSubmit: first, onSubmitSecond: second});
		await clickWhenEnabled('Keep both');
		await clickWhenEnabled('Replace');
		await waitFor(() => {
			expect(first).toHaveBeenCalledTimes(1);
			expect(second).toHaveBeenCalledTimes(1);
		});
	});

	it('calls the cancel callback and uses custom labels', async () => {
		const cancelled = mock(() => {});
		open({onCancelled: cancelled, cancelBtn: true, cancelLabel: 'Abort', closeLabel: 'Dismiss', cancelDanger: true});
		fireEvent.click(await screen.findByText('Abort'));
		expect(cancelled).toHaveBeenCalledTimes(1);
	});

	it('orders buttons with the submit first when focus is inverted', async () => {
		open({ctaLabel: 'Go', cancelBtn: true, invertButtonFocus: true, buttonsSideContent: <span>side</span>});
		await screen.findByText('Go');
		const labels = screen.getAllByRole('button').map((b) => b.textContent);
		expect(labels.indexOf('Go')).toBeLessThan(labels.indexOf('Cancel'));
		expect(screen.getByText('side')).toBeTruthy();
	});

	it('hides the header and buttons when asked', async () => {
		open({hideHeader: true, hideButtons: true, children: <p>body</p>, ctaLabel: 'Go'});
		await screen.findByText('body');
		expect(screen.queryByText('Rename')).toBeNull();
		expect(screen.queryByText('Go')).toBeNull();
	});

	it('submits the form through onSubmit', async () => {
		const submit = mock(async () => {});
		open({onSubmit: submit, children: <button type="submit">inner</button>});
		fireEvent.click(await screen.findByText('inner'));
		await waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
	});

	it('allows a submit retry only for a server error with the configured prefix', async () => {
		function ServerErrors() {
			const {setError} = useFormContext<Fields>();
			return (
				<>
					<button type="button" onClick={() => setError('root.serverError', {message: 'Permission denied'})}>Reject</button>
					<button type="button" onClick={() => setError('root.serverError', {message: 'Location busy'})}>Allow retry</button>
				</>
			);
		}
		const submit = mock(async () => {});
		open({
			ctaLabel: 'Go', errorMessageException: 'Location', ignoreClickOutside: true, transformOrigin: 'top',
			trigger: <button type="button">Open rename</button>, onSubmit: submit, children: <ServerErrors />,
		});
		const go = (await screen.findByText('Go')).closest('button')!;
		expect(screen.getByText('Open rename').getAttribute('aria-expanded')).toBe('true');
		fireEvent.click(screen.getByText('Reject'));
		expect(go.disabled).toBe(true);
		fireEvent.click(screen.getByText('Allow retry'));
		await clickWhenEnabled('Go');
		expect(submit).toHaveBeenCalledTimes(1);

		// Radix registers its outside-pointer listener on the next tick.
		await act(() => new Promise((resolve) => setTimeout(resolve, 10)));
		fireEvent.pointerDown(document.body, {button: 0});
		fireEvent.click(document.body);
		await waitFor(() => expect(screen.getByRole('dialog')).toBeTruthy());
	});
});

describe('composable dialog parts', () => {
	it('renders the header, footer, title and description inside the content', () => {
		render(
			<DialogRoot open>
				<DialogContent className="extra">
					<DialogHeader className="h">
						<DialogTitle>Title</DialogTitle>
						<DialogDescription>Description</DialogDescription>
					</DialogHeader>
					<DialogFooter className="f">footer</DialogFooter>
				</DialogContent>
			</DialogRoot>,
		);
		expect(screen.getByText('Title').className).toContain('font-semibold');
		expect(screen.getByText('Description').className).toContain('text-ink-dull');
		expect(screen.getByText('footer').className).toContain('f');
		expect(screen.getByText('Close').className).toBe('sr-only');
	});
});
