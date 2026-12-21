import {afterEach, describe, expect, it, mock} from 'bun:test';
import {act, cleanup, fireEvent, render, renderHook, screen, waitFor} from './setup';
import {Folder} from '@phosphor-icons/react';

import {CheckBox, RadixCheckbox} from '../Checkbox';
import {Collapsible, CollapsibleContent, CollapsibleTrigger} from '../Collapsible';
import {ContextMenu, ContextMenuDivItem, useContextMenuContext} from '../ContextMenu';
import * as Dropdown from '../Dropdown';
import {DropdownMenu} from '../DropdownMenu';
import {Popover, usePopover} from '../Popover';
import {Item as RadioItem, Root as RadioRoot} from '../RadioGroup';
import {
	Select,
	SelectContent,
	SelectGroup,
	SelectItem,
	SelectLabel,
	SelectOption,
	SelectRoot,
	SelectSeparator,
	SelectTrigger,
	SelectValue,
} from '../Select';
import {Slider} from '../Slider';
import {Switch} from '../Switch';
import {Content as TabsContent, List as TabsList, Root as TabsRoot, Trigger as TabsTrigger} from '../Tabs';
import {ToggleGroup} from '../ToggleGroup';
import {Kbd, Tooltip, TooltipContent, TooltipProvider, TooltipRoot, TooltipTrigger} from '../Tooltip';

afterEach(() => {
	cleanup();
});

describe('ContextMenu', () => {
	it('opens on right click and runs enabled items only', async () => {
		const onCopy = mock(() => {});
		const onDisabled = mock(() => {});
		const onOpenChange = mock((_: boolean) => {});
		render(
			<ContextMenu.Root trigger={<div>target</div>} onOpenChange={onOpenChange} className="menu">
				<ContextMenu.Item label="Copy" keybind="⌘C" icon={Folder} iconProps={{weight: 'fill'}} onClick={onCopy} />
				<ContextMenu.Item label="Locked" disabled onClick={onDisabled} variant="danger" />
				<ContextMenu.Separator className="sep" />
				<ContextMenu.CheckboxItem label="Hidden files" keybind="⌘H" checked variant="dull" />
				<ContextMenu.SubMenu label="More" icon={Folder}>
					<ContextMenu.Item label="Nested" />
				</ContextMenu.SubMenu>
			</ContextMenu.Root>,
		);
		fireEvent.contextMenu(screen.getByText('target'));
		expect(await screen.findByText('Copy')).toBeTruthy();
		expect(onOpenChange).toHaveBeenCalledWith(true);
		expect(screen.getByText('⌘C')).toBeTruthy();
		expect(screen.getByText('Hidden files')).toBeTruthy();
		expect(screen.getByText('More')).toBeTruthy();
		fireEvent.click(screen.getByText('Locked'));
		expect(onDisabled).not.toHaveBeenCalled();
		fireEvent.click(screen.getByText('Copy'));
		expect(onCopy).toHaveBeenCalledTimes(1);
	});

	it('does not open when disabled', () => {
		render(
			<ContextMenu.Root trigger={<div>locked</div>} disabled>
				<ContextMenu.Item label="Never" />
			</ContextMenu.Root>,
		);
		fireEvent.contextMenu(screen.getByText('locked'));
		expect(screen.queryByText('Never')).toBeNull();
	});

	it('renders a div item with children or with a right arrow', () => {
		render(
			<>
				<ContextMenuDivItem rightArrow label="Arrow" />
				<ContextMenuDivItem>child</ContextMenuDivItem>
			</>,
		);
		expect(screen.getByText('Arrow').parentElement!.querySelector('svg')).toBeTruthy();
		expect(screen.getByText('child')).toBeTruthy();
	});

	it('requires a provider only in suspense mode', () => {
		expect(renderHook(() => useContextMenuContext()).result.current).toBeNull();
		const original = console.error;
		console.error = () => {};
		try {
			expect(() => renderHook(() => useContextMenuContext({suspense: true}))).toThrow(
				'ContextMenuContext.Provider not found!',
			);
		} finally {
			console.error = original;
		}
	});
});

describe('DropdownMenu', () => {
	it('renders every item kind when open', () => {
		const onSelect = mock(() => {});
		render(
			<DropdownMenu.Root open>
				<DropdownMenu.Trigger>open</DropdownMenu.Trigger>
				<DropdownMenu.Content className="content">
					<DropdownMenu.Label inset>Label</DropdownMenu.Label>
					<DropdownMenu.Group>
						<DropdownMenu.Item inset onSelect={onSelect}>
							Item
						</DropdownMenu.Item>
					</DropdownMenu.Group>
					<DropdownMenu.CheckboxItem checked>Check</DropdownMenu.CheckboxItem>
					<DropdownMenu.Separator />
					<DropdownMenu.RadioGroup value="a">
						<DropdownMenu.RadioItem value="a">Radio</DropdownMenu.RadioItem>
					</DropdownMenu.RadioGroup>
					<DropdownMenu.Sub open>
						<DropdownMenu.SubTrigger inset>Sub</DropdownMenu.SubTrigger>
						<DropdownMenu.SubContent>Inner</DropdownMenu.SubContent>
					</DropdownMenu.Sub>
				</DropdownMenu.Content>
			</DropdownMenu.Root>,
		);
		expect(screen.getByText('Label').className).toContain('pl-8');
		expect(screen.getByText('Check').getAttribute('aria-checked')).toBe('true');
		expect(screen.getByText('Radio').getAttribute('aria-checked')).toBe('true');
		expect(screen.getByText('Sub').querySelector('svg')).toBeTruthy();
		fireEvent.click(screen.getByText('Item'));
		expect(onSelect).toHaveBeenCalledTimes(1);
	});
});

describe('Dropdown (Headless UI)', () => {
	it('opens its items and runs a button item', async () => {
		const onClick = mock(() => {});
		const errors: unknown[] = [];
		const original = console.error;
		console.error = (...args: unknown[]) => errors.push(args.join(' '));
		render(
			<Dropdown.Root button={<Dropdown.Button>Sort</Dropdown.Button>} align="right" itemsClassName="items">
				<Dropdown.Section>
					<Dropdown.Item icon={Folder} iconClassName="ic" selected onClick={onClick}>
						Name
					</Dropdown.Item>
					<Dropdown.Item to="/docs" active>
						Docs
					</Dropdown.Item>
				</Dropdown.Section>
				<Dropdown.Separator />
			</Dropdown.Root>,
		);
		fireEvent.click(screen.getByText('Sort'));
		const name = await screen.findByText('Name');
		expect(screen.getByText('Docs').closest('a')!.getAttribute('href')).toBe('/docs');
		fireEvent.click(name);
		expect(onClick).toHaveBeenCalledTimes(1);
		console.error = original;
		// Style props must not leak to the DOM as unknown attributes.
		expect(errors.filter((e) => String(e).includes('non-boolean attribute'))).toEqual([]);
		expect(name.closest('button')!.hasAttribute('iconclassname')).toBe(false);
	});
});

describe('Select', () => {
	it('shows the selected option label', () => {
		render(
			<Select value="b" onChange={() => {}} placeholder="Pick" size="md" containerClassName="wrap">
				<SelectOption value="a">Alpha</SelectOption>
				<SelectOption value="b" default>
					Beta
				</SelectOption>
			</Select>,
		);
		expect(screen.getByRole('combobox').textContent).toContain('Beta');
	});

	it('opens from the keyboard and reports the chosen value', async () => {
		const onChange = mock((_: string) => {});
		render(
			<Select value="a" onChange={onChange}>
				<SelectOption value="a">Alpha</SelectOption>
				<SelectOption value="b">Beta</SelectOption>
			</Select>,
		);
		const trigger = screen.getByRole('combobox');
		fireEvent.keyDown(trigger, {key: 'Enter'});
		const option = await screen.findByRole('option', {name: 'Beta'});
		fireEvent.keyDown(option, {key: 'Enter'});
		await waitFor(() => expect(onChange).toHaveBeenCalledWith('b'));
	});

	it('renders the composable parts when open', () => {
		render(
			<SelectRoot open value="x">
				<SelectTrigger className="trigger">
					<SelectValue />
				</SelectTrigger>
				<SelectContent position="popper">
					<SelectGroup>
						<SelectLabel>Group</SelectLabel>
						<SelectItem value="x">Ex</SelectItem>
						<SelectSeparator />
						<SelectItem value="y" disabled>
							Why
						</SelectItem>
					</SelectGroup>
				</SelectContent>
			</SelectRoot>,
		);
		expect(screen.getByText('Group').className).toContain('font-semibold');
		expect(screen.getAllByRole('option')).toHaveLength(2);
	});
});

describe('Popover', () => {
	it('renders its content when open and exposes a state hook', () => {
		const {result} = renderHook(() => usePopover());
		expect(result.current.open).toBe(false);
		act(() => result.current.setOpen(true));
		expect(result.current.open).toBe(true);

		render(
			<Popover.Root open>
				<Popover.Trigger>trigger</Popover.Trigger>
				<Popover.Content className="pop" style={{color: 'red'}}>
					content
				</Popover.Content>
			</Popover.Root>,
		);
		expect(screen.getByText('content').className).toContain('pop');
	});
});

describe('Tooltip', () => {
	it('shows the label and one key cap per keybind', async () => {
		render(
			<TooltipProvider delayDuration={0}>
				<Tooltip label="Copy" keybinds={['⌘', 'C', 'Ctrl']} position="top" labelClassName="lbl">
					<span>hover me</span>
				</Tooltip>
			</TooltipProvider>,
		);
		fireEvent.focus(screen.getByText('hover me'));
		await waitFor(() => expect(screen.getAllByText('Copy').length).toBeGreaterThan(0));
		expect(screen.getAllByText('⌘').length).toBeGreaterThan(0);
		expect(screen.getAllByText('C').length).toBeGreaterThan(0);
		expect(screen.getAllByText('Ctrl').length).toBeGreaterThan(0);
	});

	it('wraps a child directly with asChild and renders composable content', () => {
		render(
			<TooltipProvider>
				<Tooltip label="" asChild>
					<button>child</button>
				</Tooltip>
				<TooltipRoot open>
					<TooltipTrigger>t</TooltipTrigger>
					<TooltipContent className="tc">tip</TooltipContent>
				</TooltipRoot>
			</TooltipProvider>,
		);
		expect(screen.getByText('child').tagName).toBe('BUTTON');
		expect(screen.getAllByText('tip').length).toBeGreaterThan(0);
		render(<Kbd className="k">K</Kbd>);
		expect(screen.getByText('K').tagName).toBe('KBD');
	});
});

describe('form controls', () => {
	it('toggles checkboxes and switches', () => {
		const onChecked = mock((_: boolean | 'indeterminate') => {});
		const onSwitch = mock((_: boolean) => {});
		render(
			<>
				<CheckBox aria-label="plain" />
				<RadixCheckbox name="agree" label="Agree" labelClassName="lab" onCheckedChange={onChecked} />
				<Switch aria-label="toggle" size="lg" onCheckedChange={onSwitch} thumbClassName="thumb" />
			</>,
		);
		expect((screen.getByLabelText('plain') as HTMLInputElement).type).toBe('checkbox');
		fireEvent.click(screen.getByRole('checkbox', {name: 'Agree'}));
		expect(onChecked).toHaveBeenCalledWith(true);
		fireEvent.click(screen.getByRole('switch'));
		expect(onSwitch).toHaveBeenCalledWith(true);
	});

	it('selects a radio item and renders a slider', () => {
		const onValueChange = mock((_: string) => {});
		render(
			<>
				<RadioRoot onValueChange={onValueChange} className="radios">
					<RadioItem value="one">One</RadioItem>
					<RadioItem value="two" disabled>
						Two
					</RadioItem>
				</RadioRoot>
				<Slider aria-label="Volume" defaultValue={[30]} max={100} />
			</>,
		);
		fireEvent.click(screen.getAllByRole('radio')[0]!);
		expect(onValueChange).toHaveBeenCalledWith('one');
		expect(screen.getByText('Two').parentElement!.className).toContain('opacity-30');
		const slider = screen.getByRole('slider',{name:'Volume'});
		expect(slider.getAttribute('aria-valuenow')).toBe('30');
		fireEvent.keyDown(slider,{key:'ArrowRight'});
		expect(slider.getAttribute('aria-valuenow')).toBe('31');
	});

	it('changes the toggle group only to a new value', () => {
		const onChange = mock((_: string) => {});
		render(
			<ToggleGroup
				value="grid"
				onChange={onChange}
				disabled={false}
				options={[
					{value: 'grid', label: 'Grid', icon: Folder, title: 'Grid view'},
					{value: 'list', label: 'List', className: 'item'},
				]}
			/>,
		);
		fireEvent.click(screen.getByText('List'));
		// Clicking the selected item would clear the value; the group ignores that.
		fireEvent.click(screen.getByText('Grid'));
		expect(onChange.mock.calls).toEqual([['list']]);
	});

	it('marks disabled toggle groups', () => {
		render(<ToggleGroup value="a" onChange={() => {}} disabled options={[{value: 'a', label: 'A'}]} />);
		expect(screen.getByText('A').className).toContain('opacity-50');
	});
});

describe('Tabs and Collapsible', () => {
	it('switches tabs on activation', () => {
		render(
			<TabsRoot defaultValue="a">
				<TabsList>
					<TabsTrigger value="a">A</TabsTrigger>
					<TabsTrigger value="b">B</TabsTrigger>
				</TabsList>
				<TabsContent value="a">first</TabsContent>
				<TabsContent value="b">second</TabsContent>
			</TabsRoot>,
		);
		expect(screen.getByText('first')).toBeTruthy();
		fireEvent.mouseDown(screen.getByText('B'));
		expect(screen.getByText('second')).toBeTruthy();
	});

	it('expands the collapsible content', () => {
		render(
			<Collapsible>
				<CollapsibleTrigger className="t">More</CollapsibleTrigger>
				<CollapsibleContent className="c">Hidden</CollapsibleContent>
			</Collapsible>,
		);
		expect(screen.queryByText('Hidden')).toBeNull();
		fireEvent.click(screen.getByText('More'));
		expect(screen.getByText('Hidden').className).toContain('overflow-hidden');
	});
});

it('opens a context menu with Shift+F10 and activates a command with Enter', async () => {
	const copy = mock(() => {});
	render(
		<ContextMenu.Root trigger={<div>Document</div>}>
			<ContextMenu.Item label="Copy" onClick={copy} />
		</ContextMenu.Root>
	);
	const target = screen.getByText('Document');
	expect(target.tabIndex).toBe(0);
	target.focus();
	fireEvent.keyDown(target, {key: 'F10', shiftKey: true});
	const item = await screen.findByRole('menuitem', {name: 'Copy'});
	item.focus();
	fireEvent.keyDown(item, {key: 'Enter'});
	expect(copy).toHaveBeenCalledTimes(1);
});
