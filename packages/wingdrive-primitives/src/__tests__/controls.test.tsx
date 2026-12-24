import {afterEach, describe, expect, it, mock} from 'bun:test';
import {cleanup, fireEvent, render, screen} from './setup';
import {Folder} from '@phosphor-icons/react';
import {createRef, type ComponentProps} from 'react';

import {Badge} from '../Badge';
import {Banner} from '../Banner';
import {Button} from '../Button';
import {Card, CardContent, CardDescription, CardFooter, CardHeader, CardTitle} from '../Card';
import {CircleButton} from '../CircleButton';
import {CircleButtonGroup} from '../CircleButtonGroup';
import {CircularProgress} from '../CircularProgress';
import {Divider} from '../Divider';
import {FilterButton} from '../FilterButton';
import {InfoBanner, InfoBannerSubtext, InfoBannerText} from '../InfoBanner';
import {Input, Label, PasswordInput, SearchInput, TextArea} from '../Input';
import {keySymbols, modifierSymbols, ModifierKeys} from '../keys';
import {Card as LayoutCard, GridLayout} from '../Layout';
import {Loader} from '../Loader';
import {NumberStepper} from '../NumberStepper';
import {OptionList, OptionListItem} from '../OptionList';
import {ProgressBar} from '../ProgressBar';
import {SearchBar} from '../SearchBar';
import {SelectPill} from '../SelectPill';
import {SelectTriggerButton} from '../SelectTriggerButton';
import {ShinyButton} from '../ShinyButton';
import {ShinyToggle} from '../ShinyToggle';
import {Shortcut} from '../Shortcut';
import {TabBar, TabBarItem} from '../TabBar';
import {CategoryHeading, ScreenHeading} from '../Typography';
import {tw} from '../utils';
import {WingItem} from '../WingItem';

afterEach(() => {
	cleanup();
});

describe('Button', () => {
	it('renders a button that a loading state disables', () => {
		const onClick = mock(() => {});
		render(
			<Button loading onClick={onClick} variant="accent" size="md">
				Save
			</Button>,
		);
		const button = screen.getByText('Save') as HTMLButtonElement;
		expect(button.tagName).toBe('BUTTON');
		expect(button.type).toBe('button');
		expect(button.disabled).toBe(true);
		expect(button.className).toContain('opacity-70');
	});

	it('renders a link when given an href', () => {
		render(
			<Button href="https://example.com" loading>
				Docs
			</Button>,
		);
		const link = screen.getByText('Docs') as HTMLAnchorElement;
		expect(link.tagName).toBe('A');
		expect(link.getAttribute('href')).toBe('https://example.com');
		expect(link.className).toContain('no-underline');
	});
});

describe('Input family', () => {
	it('renders an icon component on the left and stops key events from bubbling', () => {
		const onKeyDown = mock(() => {});
		const ref = createRef<HTMLInputElement>();
		render(
			<div onKeyDown={onKeyDown}>
				<Input ref={ref} icon={Folder} placeholder="name" size="xs" error />
			</div>,
		);
		const input = screen.getByPlaceholderText('name') as HTMLInputElement;
		expect(ref.current).toBe(input);
		expect(input.getAttribute("aria-invalid")).toBe("true");
		expect(input.getAttribute('autocomplete')).toBe('off');
		expect(input.className).toContain('pl-0');
		expect(input.className).toContain('!py-0');
		fireEvent.keyDown(input, {key: 'a'});
		expect(onKeyDown).not.toHaveBeenCalled();
	});

	it('renders an element icon on the right and right-side content', () => {
		render(
			<Input
				icon={<span>icon</span>}
				iconPosition="right"
				right={<span>suffix</span>}
				placeholder="value"
				autoComplete="email"
			/>,
		);
		const input = screen.getByPlaceholderText('value');
		expect(screen.getByText('icon')).toBeTruthy();
		expect(screen.getByText('suffix')).toBeTruthy();
		expect(input.getAttribute('autocomplete')).toBe('email');
		expect(input.className).toContain('pr-0');
	});

	it('renders a large right slot with wider padding', () => {
		render(<Input size="lg" right={<span>R</span>} placeholder="lg" />);
		expect(screen.getByText('R').parentElement!.className).toContain('px-[5px]');
	});

	it('renders the search input with its magnifying glass', () => {
		const {container} = render(<SearchInput placeholder="search" />);
		expect(container.querySelector('svg')).toBeTruthy();
	});

	it('renders a text area that swallows key events', () => {
		const onKeyDown = mock(() => {});
		render(
			<div onKeyDown={onKeyDown}>
				<TextArea placeholder="notes" className="extra" />
			</div>,
		);
		const area = screen.getByPlaceholderText('notes');
		fireEvent.keyDown(area, {key: 'Enter'});
		expect(onKeyDown).not.toHaveBeenCalled();
		expect(area.className).toContain('extra');
	});

	it('links a label to its input through the slug', () => {
		render(<Label slug="field">Field</Label>);
		expect(screen.getByText('Field').getAttribute('for')).toBe('field');
	});

	it('toggles password visibility', () => {
		render(<PasswordInput placeholder="secret" />);
		const input = screen.getByPlaceholderText('secret') as HTMLInputElement;
		expect(input.type).toBe('password');
		fireEvent.click(screen.getByLabelText('Show Password'));
		expect(input.type).toBe('text');
		fireEvent.click(screen.getByLabelText('Hide Password'));
		expect(input.type).toBe('password');
	});

	it('delivers password keystrokes to the input handler but keeps them out of app shortcuts', () => {
		const onKeyDown = mock(() => {});
		const onShortcut = mock(() => {});
		render(
			<div onKeyDown={onShortcut}>
				<PasswordInput placeholder="secret" onKeyDown={onKeyDown} />
			</div>,
		);
		fireEvent.keyDown(screen.getByPlaceholderText('secret'), {key: 'Enter'});
		expect(onKeyDown).toHaveBeenCalledTimes(1);
		expect(onShortcut).not.toHaveBeenCalled();
	});
});

describe('NumberStepper', () => {
	function Stepper(props: Partial<ComponentProps<typeof NumberStepper>>) {
		return <NumberStepper value={5} onChange={() => {}} {...props} />;
	}

	it('steps up and down within the bounds', () => {
		const onChange = mock((_: number) => {});
		render(<Stepper value={5} min={0} max={6} step={2} onChange={onChange} label="Workers" description="Parallel jobs" />);
		const [minus, plus] = screen.getAllByRole('button') as HTMLButtonElement[];
		fireEvent.click(plus!);
		fireEvent.click(minus!);
		expect(onChange.mock.calls).toEqual([[6], [3]]);
		expect(screen.getByText('Workers')).toBeTruthy();
		expect(screen.getByText('Parallel jobs')).toBeTruthy();
	});

	it('disables the buttons at the limits', () => {
		render(<Stepper value={0} min={0} max={0} />);
		const buttons = screen.getAllByRole('button') as HTMLButtonElement[];
		expect(buttons.every((b) => b.disabled)).toBe(true);
	});

	it('steps floats without rounding and shows one decimal', () => {
		const onChange = mock((_: number) => {});
		render(<Stepper value={1.5} allowFloat step={0.5} onChange={onChange} suffix="x" />);
		expect(screen.getByText('1.5x')).toBeTruthy();
		const [minus, plus] = screen.getAllByRole('button');
		fireEvent.click(plus!);
		fireEvent.click(minus!);
		expect(onChange.mock.calls).toEqual([[2], [1]]);
	});

	it('edits the value on double click and commits a clamped number on Enter', () => {
		const onChange = mock((_: number) => {});
		render(<Stepper value={5} max={10} onChange={onChange} />);
		fireEvent.doubleClick(screen.getByText('5'));
		const input = screen.getByRole('textbox') as HTMLInputElement;
		expect(input.value).toBe('5');
		fireEvent.change(input, {target: {value: '42'}});
		fireEvent.keyDown(input, {key: 'Enter'});
		expect(onChange).toHaveBeenCalledWith(10);
		expect(screen.queryByRole('textbox')).toBeNull();
	});

	it('ignores input that is not a number and cancels on Escape', () => {
		const onChange = mock((_: number) => {});
		render(<Stepper value={2.5} allowFloat onChange={onChange} />);
		fireEvent.doubleClick(screen.getByText('2.5'));
		const input = screen.getByRole('textbox');
		fireEvent.change(input, {target: {value: 'abc'}});
		fireEvent.blur(input);
		expect(onChange).not.toHaveBeenCalled();
		fireEvent.doubleClick(screen.getByText('2.5'));
		fireEvent.keyDown(screen.getByRole('textbox'), {key: 'Escape'});
		expect(screen.queryByRole('textbox')).toBeNull();
	});

	it('does not start editing while disabled', () => {
		render(<Stepper value={3} disabled />);
		fireEvent.doubleClick(screen.getByText('3'));
		expect(screen.queryByRole('textbox')).toBeNull();
	});

	it('shows progress relative to the range', () => {
		const {container} = render(<Stepper value={5} min={0} max={20} showProgress />);
		const bar = container.querySelector('.bg-accent') as HTMLElement;
		expect(bar.style.width).toBe('25%');
	});

	it('shows a full bar when the range is empty instead of NaN', () => {
		const {container} = render(<Stepper value={4} min={4} max={4} showProgress />);
		const bar = container.querySelector('.bg-accent') as HTMLElement;
		expect(bar.style.width).toBe('100%');
	});
});

describe('CircularProgress', () => {
	it('draws the progress stroke from the percentage', () => {
		const {container} = render(<CircularProgress radius={10} progress={50} pointerRadius={2} className="ring" />);
		const progress = container.querySelector('.progress-stroke') as SVGCircleElement;
		const circumference = 10 * 2 * Math.PI;
		expect(Number.parseFloat(progress.style.strokeDashoffset)).toBeCloseTo(circumference / 2, 3);
		expect(container.querySelector('.pointer-stroke')).toBeTruthy();
		expect(container.querySelector('.track-stroke')).toBeTruthy();
		expect((container.firstChild as HTMLElement).style.width).toBe('60px');
	});

	it('treats NaN as zero progress and hides strokes with zero width', () => {
		const {container} = render(
			<CircularProgress radius={10} progress={Number.NaN} strokeWidth={0} trackStrokeWidth={0} />,
		);
		expect(container.querySelector('.progress-stroke')).toBeNull();
		expect(container.querySelector('.track-stroke')).toBeNull();
	});

	it('starts at zero and animates to the progress after the delay', async () => {
		const {container} = render(<CircularProgress radius={10} progress={100} initialAnimation initialAnimationDelay={1} />);
		const stroke = () => Number.parseFloat((container.querySelector('.progress-stroke') as SVGCircleElement).style.strokeDashoffset);
		expect(stroke()).toBeCloseTo(10 * 2 * Math.PI, 3);
		await new Promise((r) => setTimeout(r, 20));
		expect(stroke()).toBeCloseTo(0, 3);
	});
});

describe('ProgressBar', () => {
	it('renders an indeterminate bar while pending', () => {
		const {container} = render(<ProgressBar pending percent={50} />);
		expect(container.querySelector('.indeterminate-progress-bar')).toBeTruthy();
	});

	it('computes the width from value and total', () => {
		const {container} = render(<ProgressBar value={1} total={3} />);
		expect((container.querySelector('.bg-accent') as HTMLElement).style.width).toBe('33%');
	});

	it('uses the percent directly', () => {
		const {container} = render(<ProgressBar percent={70} />);
		expect((container.querySelector('.bg-accent') as HTMLElement).style.width).toBe('70%');
	});

	it('shows zero instead of NaN when the total is zero', () => {
		const {container} = render(<ProgressBar value={0} total={0} />);
		expect((container.querySelector('.bg-accent') as HTMLElement).style.width).toBe('0%');
	});
});

describe('SearchBar', () => {
	it('keeps its own value when uncontrolled and clears it', () => {
		const onClear = mock(() => {});
		render(<SearchBar onClear={onClear} />);
		const input = screen.getByPlaceholderText('Search...') as HTMLInputElement;
		fireEvent.change(input, {target: {value: 'photos'}});
		expect(input.value).toBe('photos');
		fireEvent.click(screen.getByLabelText('Clear Search'));
		expect(input.value).toBe('');
		expect(onClear).toHaveBeenCalledTimes(1);
		expect(screen.queryByLabelText('Clear Search')).toBeNull();
	});

	it('reports changes and clears through onChange when controlled', () => {
		const onChange = mock((_: string) => {});
		render(<SearchBar value="abc" onChange={onChange} placeholder="Find" />);
		fireEvent.change(screen.getByPlaceholderText('Find'), {target: {value: 'abcd'}});
		fireEvent.click(screen.getByLabelText('Clear Search'));
		expect(onChange.mock.calls).toEqual([['abcd'], ['']]);
	});
});

describe('CircleButton', () => {
	it('names an icon-only button by its title', () => {
		render(<CircleButton icon={Folder} title="Open" />);
		expect(screen.getByLabelText('Open').querySelector('svg')).toBeTruthy();
	});

	it('maps the legacy active props to variants', () => {
		render(
			<>
				<CircleButton active activeAccent>
					accent
				</CircleButton>
				<CircleButton active>active</CircleButton>
				<CircleButton variant="solid" size="sm">
					solid
				</CircleButton>
			</>,
		);
		expect(screen.getByText('accent').parentElement!.className).toContain('bg-accent/20');
		expect(screen.getByText('active').parentElement!.className).toContain('bg-app-overlay');
		expect(screen.getByText('active').parentElement!.getAttribute('aria-label')).toBeNull();
	});

	it('groups buttons with dividers between them', () => {
		const {container} = render(
			<CircleButtonGroup className="group">
				<CircleButton className="one">1</CircleButton>
				text
				<CircleButton>2</CircleButton>
			</CircleButtonGroup>,
		);
		expect(container.textContent).toContain('text');
		expect(screen.getByText('1').parentElement!.className).toContain('!rounded-none');
		expect(screen.getByText('1').parentElement!.className).toContain('one');
		expect(container.querySelectorAll('.w-px')).toHaveLength(1);
	});
});

describe('ShinyButton and ShinyToggle', () => {
	it('renders an icon component with a gradient and a link variant', () => {
		const {container} = render(
			<>
				<ShinyButton icon={Folder} size="small" glow="sm">
					Download
				</ShinyButton>
				<ShinyButton href="/get" icon={<span>i</span>}>
					Get
				</ShinyButton>
				<ShinyButton>Default</ShinyButton>
			</>,
		);
		expect(container.querySelector('linearGradient')).toBeTruthy();
		expect(screen.getByText('Get').closest('a')!.getAttribute('href')).toBe('/get');
		expect(screen.getByText('Download').className).toContain('text-sm');
		expect(screen.getByText('Default').closest('button')!.querySelector('svg')).toBeTruthy();
	});

	it('marks the selected option and reports clicks', () => {
		const onChange = mock((_: string) => {});
		render(
			<ShinyToggle
				value="all"
				onChange={onChange}
				options={[
					{value: 'all', label: 'All', count: 3},
					{value: 'mine', label: 'Mine'},
				]}
			/>,
		);
		expect(screen.getByText('All (3)').className).toContain('text-accent-ink');
		fireEvent.click(screen.getByText('Mine'));
		expect(onChange).toHaveBeenCalledWith('mine');
	});
});

describe('TabBar', () => {
	it('shows a close button only on the active closable tab', () => {
		const onClose = mock(() => {});
		const onClick = mock(() => {});
		render(
			<TabBar trailing={<span>new</span>}>
				<TabBarItem label="One" active onClose={onClose} onClick={onClick} />
				<TabBarItem label="Two" onClose={() => {}} />
				<TabBarItem label="Three" active closable={false} />
			</TabBar>,
		);
		const close = screen.getAllByLabelText('Close tab');
		expect(close).toHaveLength(1);
		fireEvent.click(close[0]!);
		expect(onClose).toHaveBeenCalledTimes(1);
		expect(onClick).not.toHaveBeenCalled();
		expect(screen.getByText('new')).toBeTruthy();
	});

	it('uses a custom close icon', () => {
		render(<TabBarItem label="Only" active onClose={() => {}} closeIcon={<span>x</span>} />);
		expect(screen.getByLabelText('Close tab').textContent).toBe('x');
	});
});

describe('WingItem', () => {
	it('renders an image URL, a color dot, a custom element or an icon', () => {
		const onClick = mock(() => {});
		const {container} = render(
			<>
				<WingItem icon="/icon.png" label="Image" onClick={onClick} active />
				<WingItem color="#ff0000" label="Tag" />
				<WingItem iconElement={<span>thumb</span>} label="Custom" right={<span>3</span>} />
				<WingItem icon={Folder} label="Icon" />
			</>,
		);
		expect(container.querySelector('img')!.getAttribute('src')).toBe('/icon.png');
		expect((container.querySelector('.rounded-full') as HTMLElement).style.backgroundColor).toBeTruthy();
		expect(screen.getByText('thumb')).toBeTruthy();
		expect(screen.getByText('Icon').parentElement!.querySelector('svg')).toBeTruthy();
		fireEvent.click(screen.getByText('Image'));
		expect(onClick).toHaveBeenCalledTimes(1);
		expect(screen.getByText('Image').parentElement!.className).toContain('text-sidebar-ink');
	});
});

describe('simple presentational components', () => {
	it('render their content and variants', () => {
		const {container} = render(
			<>
				<Badge variant="secondary" size="sm">
					badge
				</Badge>
				<Banner variant="error">banner</Banner>
				<Banner variant="success" showDot={false}>
					ok
				</Banner>
				<Card variant="dark">
					<CardHeader>
						<CardTitle>title</CardTitle>
						<CardDescription>desc</CardDescription>
					</CardHeader>
					<CardContent>content</CardContent>
					<CardFooter>footer</CardFooter>
				</Card>
				<Divider className="div" />
				<FilterButton active label="Filter" />
				<FilterButton>child</FilterButton>
				<InfoBanner icon={<span>i</span>} variant="warning">
					<InfoBannerText>text</InfoBannerText>
					<InfoBannerSubtext>sub</InfoBannerSubtext>
				</InfoBanner>
				<LayoutCard>layout</LayoutCard>
				<GridLayout>grid</GridLayout>
				<Loader className="l" color="red" />
				<OptionList>
					<OptionListItem selected size="sm">
						opt
					</OptionListItem>
					<OptionListItem>other</OptionListItem>
				</OptionList>
				<SelectPill variant="ghost" size="lg">
					pill
				</SelectPill>
				<SelectPill hideCaret>nocaret</SelectPill>
				<SelectTriggerButton placeholder="Pick" />
				<SelectTriggerButton>chosen</SelectTriggerButton>
				<Shortcut chars="⌘K" className="kbd" />
				<CategoryHeading>cat</CategoryHeading>
				<ScreenHeading>screen</ScreenHeading>
			</>,
		);
		expect(screen.getAllByRole('alert')).toHaveLength(2);
		expect(screen.getByText('title').tagName).toBe('H3');
		expect(container.querySelector('.div')!.className).toContain('h-[1px]');
		expect(screen.getByText('Filter').className).toContain('bg-accent');
		expect(screen.getByText('child')).toBeTruthy();
		expect(screen.getByText('opt').className).toContain('bg-app-selected');
		expect(screen.getByText('other').getAttribute('type')).toBe('button');
		expect(screen.getByText('Pick')).toBeTruthy();
		expect(screen.getByText('chosen')).toBeTruthy();
		expect(screen.getByText('⌘K').tagName).toBe('KBD');
		expect(screen.getByText('cat').className).toContain('text-xs');
		expect(screen.getByText('screen').className).toContain('text-xl');
		expect(screen.getByText('layout').className).toContain('rounded-md');
		expect(screen.getByText('nocaret').parentElement!.querySelector('svg')).toBeNull();
	});
});

describe('tw', () => {
	it('builds components from intrinsic tags and other components with merged classes', () => {
		const Box = tw.div`p-2`;
		const Fancy = tw(Button)`rounded-none`;
		const ref = createRef<HTMLDivElement>();
		render(
			<>
				<Box ref={ref} className="extra">
					box
				</Box>
				<Fancy>fancy</Fancy>
			</>,
		);
		expect(ref.current!.className).toBe('p-2 extra');
		expect(screen.getByText('fancy').className).toContain('rounded-none');
	});
});

describe('keys', () => {
	it('has a symbol for every modifier and a fallback for every key', () => {
		for (const key of Object.values(ModifierKeys)) expect(modifierSymbols[key].Other).toBeTruthy();
		expect(modifierSymbols.Meta.Windows).toBe('⊞ Win');
		expect(keySymbols.Enter!.Other).toBe('↵');
	});
});

it('allows keyboard-only numeric editing without submitting or closing the parent dialog', () => {
	const onChange = mock((_: number) => {});
	const outer = mock(() => {});
	render(<div onKeyDown={outer}><NumberStepper label="Workers" value={4} min={1} max={8} onChange={onChange} /></div>);
	const spin = () => screen.getByRole('spinbutton', {name: 'Workers'});
	spin().focus();
	for (const key of ['ArrowUp', 'ArrowDown', 'Home', 'End', 'Enter']) fireEvent.keyDown(spin(), {key});
	expect(onChange.mock.calls).toEqual([[5], [3], [1], [8]]);
	const input = screen.getByRole('textbox', {name: 'Workers'});
	expect(document.activeElement).toBe(input);
	fireEvent.change(input, {target: {value: '6'}});
	fireEvent.keyDown(input, {key: 'Escape'});
	expect(document.activeElement).toBe(spin());
	expect(onChange.mock.calls).toHaveLength(4);
	fireEvent.keyDown(spin(), {key: ' '});
	fireEvent.change(screen.getByRole('textbox'), {target: {value: '7'}});
	fireEvent.keyDown(screen.getByRole('textbox'), {key: 'Enter'});
	expect(document.activeElement).toBe(spin());
	expect(onChange.mock.calls.at(-1)).toEqual([7]);
	expect(outer).not.toHaveBeenCalled();
});

it('returns focus to search and respects read-only controls', () => {
	const {rerender} = render(<SearchBar value="item" placeholder="Filter" />);
	const clear = screen.getByRole('button', {name: 'Clear Search'});
	clear.focus();
	fireEvent.click(clear);
	expect(document.activeElement).toBe(screen.getByRole('textbox', {name: 'Filter'}));
	rerender(<SearchBar readOnly value="item" />);
	expect((screen.getByRole('button') as HTMLButtonElement).disabled).toBe(true);
});

it('moves tab focus without triggering close or disabled tabs', () => {
	const close = mock(() => {});
	render(<TabBar>
		<TabBarItem label="One" active onClose={close} />
		<TabBarItem label="Two" disabled />
		<TabBarItem label="Three" />
	</TabBar>);
	const first = screen.getByRole('button', {name: 'One'});
	const last = screen.getByRole('button', {name: 'Three'});
	first.focus();
	for (const [key, target] of [['ArrowRight', last], ['Home', first], ['ArrowLeft', last], ['ArrowRight', first], ['End', last]] as const) {
		fireEvent.keyDown(document.activeElement!, {key});
		expect(document.activeElement?.textContent).toBe(target.textContent);
	}
	expect(close).not.toHaveBeenCalled();
});

it('leaves unrelated keys available to the parent of a tab or stepper', () => {
	const outer = mock(() => {});
	const change = mock(() => {});
	render(<div onKeyDown={outer}>
		<NumberStepper label="Workers" value={4} onChange={change} />
		<TabBar><TabBarItem label="First" active /></TabBar>
	</div>);
	for (const control of [screen.getByRole('spinbutton'), screen.getByRole('button', {name: 'First'})]) {
		control.focus();
		expect(fireEvent.keyDown(control, {key: 'Escape'})).toBe(true);
		expect(document.activeElement).toBe(control);
	}
	expect(outer).toHaveBeenCalledTimes(2);
	expect(change).not.toHaveBeenCalled();
});
