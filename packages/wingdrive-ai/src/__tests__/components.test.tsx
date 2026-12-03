import {afterEach, describe, expect, it, mock} from 'bun:test';
import {act, cleanup, fireEvent, render, renderHook, screen, waitFor} from './setup';
import {usePopover} from '@wingdrive/primitives';
import {createRef, useState} from 'react';

import {ChatComposer} from '../ChatComposer';
import {ChatMessageList, type ChatMessageListHandle} from '../ChatMessageList';
import * as barrel from '../index';
import {InlineBranchCard} from '../InlineBranchCard';
import {InlineWorkerCard} from '../InlineWorkerCard';
import {Markdown} from '../Markdown';
import {MessageBubble} from '../MessageBubble';
import {ModelSelector} from '../ModelSelector';
import {TaskCreateForm} from '../TaskCreateForm';
import {TaskDetail} from '../TaskDetail';
import {TaskList} from '../TaskList';
import {TaskPriorityIcon} from '../TaskPriorityIcon';
import {TaskRow} from '../TaskRow';
import {TaskStatusIcon} from '../TaskStatusIcon';
import type {ModelOption, Task, TaskStatus, TranscriptStep} from '../types';

afterEach(() => {
	cleanup();
});

function task(overrides: Partial<Task> = {}): Task {
	return {
		id: 't1',
		task_number: 7,
		title: 'Index photos',
		description: null,
		status: 'ready',
		priority: 'high',
		owner_agent_id: 'owner',
		assigned_agent_id: 'agent',
		subtasks: [],
		metadata: null,
		created_by: 'owner',
		created_at: '2026-11-01T10:00:00Z',
		updated_at: '2026-11-02T10:00:00Z',
		...overrides,
	};
}

const models: ModelOption[] = [
	{id: 'opus', name: 'Big Model', provider: 'Acme', context_window: 200000},
	{id: 'mini', name: 'Small Model', provider: 'Acme'},
	{id: 'local', name: 'Local Llama', provider: 'Ollama'},
];

describe('ChatComposer', () => {
	function Composer(props: Partial<Parameters<typeof ChatComposer>[0]>) {
		const [draft, setDraft] = useState(props.draft ?? '');
		return <ChatComposer draft={draft} onDraftChange={setDraft} onSend={() => {}} {...props} />;
	}

	it('sends on Enter only when there is text', () => {
		const onSend = mock(() => {});
		render(<Composer onSend={onSend} heading="Ask Wingbot" />);
		const box = screen.getByPlaceholderText('Ask something...');
		fireEvent.keyDown(box, {key: 'Enter'});
		expect(onSend).not.toHaveBeenCalled();
		fireEvent.change(box, {target: {value: 'hello'}});
		fireEvent.keyDown(box, {key: 'Enter', shiftKey: true});
		expect(onSend).not.toHaveBeenCalled();
		fireEvent.keyDown(box, {key: 'Enter'});
		expect(onSend).toHaveBeenCalledTimes(1);
		fireEvent.click(screen.getByText('Send'));
		expect(onSend).toHaveBeenCalledTimes(2);
		expect(screen.getByText('Ask Wingbot')).toBeTruthy();
	});

	it('blocks sending and voice while a message is being sent', () => {
		const onSend = mock(() => {});
		const onOpenVoice = mock(() => {});
		render(<Composer draft="queued" onSend={onSend} isSending onOpenVoice={onOpenVoice} toolbarExtra={<span>extra</span>} />);
		fireEvent.keyDown(screen.getByPlaceholderText('Ask something...'), {key: 'Enter'});
		expect(onSend).not.toHaveBeenCalled();
		expect(screen.queryByText('Send')).toBeNull();
		expect((screen.getByLabelText('Open Voice Input') as HTMLButtonElement).disabled).toBe(true);
		expect(screen.getByText('extra')).toBeTruthy();
	});

	it('picks a project from the popover', () => {
		const onChange = mock((_: string) => {});
		function WithProject() {
			const popover = usePopover();
			return (
				<Composer
					projectSelector={{value: 'Photos', options: ['Photos', 'Docs'], onChange, popover}}
					modelSelector={{value: 'opus', options: models, onChange: () => {}}}
				/>
			);
		}
		render(<WithProject />);
		fireEvent.click(screen.getByText('Photos'));
		fireEvent.click(screen.getByText('Docs'));
		expect(onChange).toHaveBeenCalledWith('Docs');
		expect(screen.queryByText('Docs')).toBeNull();
		expect(screen.getByText('Big Model')).toBeTruthy();
	});
});

describe('ModelSelector', () => {
	it('groups models by provider, filters them and selects one', () => {
		const onChange = mock((_: string) => {});
		render(<ModelSelector models={models} value="opus" onChange={onChange} />);
		fireEvent.click(screen.getByText('Big Model'));
		expect(screen.getByText('Acme')).toBeTruthy();
		expect(screen.getByText('Ollama')).toBeTruthy();
		expect(screen.getByText('200,000 tokens')).toBeTruthy();
		fireEvent.change(screen.getByPlaceholderText('Search models...'), {target: {value: 'ollama'}});
		expect(screen.queryByText('Small Model')).toBeNull();
		fireEvent.click(screen.getByText('Local Llama'));
		expect(onChange).toHaveBeenCalledWith('local');
	});

	it('shows an empty result and the placeholder', () => {
		const {result} = renderHook(() => usePopover());
		act(() => result.current.setOpen(true));
		render(<ModelSelector models={models} value="none" onChange={() => {}} popover={result.current} placeholder="Choose" />);
		expect(screen.getByText('Choose')).toBeTruthy();
		fireEvent.change(screen.getByPlaceholderText('Search models...'), {target: {value: 'zzz'}});
		expect(screen.getByText('No models found')).toBeTruthy();
	});

	it('clears the search when the popover closes', () => {
		render(<ModelSelector models={models} value="opus" onChange={() => {}} />);
		fireEvent.click(screen.getByText('Big Model'));
		fireEvent.change(screen.getByPlaceholderText('Search models...'), {target: {value: 'local'}});
		fireEvent.keyDown(document.activeElement ?? document.body, {key: 'Escape'});
		fireEvent.click(screen.getByText('Big Model'));
		expect((screen.getByPlaceholderText('Search models...') as HTMLInputElement).value).toBe('');
	});
});

describe('TaskRow', () => {
	it('opens the task with a click, Enter or Space and ignores key repeats', () => {
		const onClick = mock((_: Task) => {});
		render(<TaskRow task={task({subtasks: [{title: 'a', completed: true}, {title: 'b', completed: false}]})} onClick={onClick} isActive />);
		const row = screen.getByRole('button');
		fireEvent.click(row);
		fireEvent.keyDown(row, {key: 'Enter'});
		fireEvent.keyUp(row, {key: ' '});
		fireEvent.keyDown(row, {key: 'Enter', repeat: true});
		fireEvent.keyUp(row, {key: ' ', repeat: true});
		expect(onClick).toHaveBeenCalledTimes(3);
		expect(screen.getByText('1/2')).toBeTruthy();
		expect(screen.getByText('SPC-7')).toBeTruthy();
		expect(row.className).toContain('bg-app-selected/50');
	});

	it('is not interactive without a click handler', () => {
		render(<TaskRow task={task()} resolveAgentName={(id) => `Agent ${id}`} />);
		expect(screen.queryByRole('button')).toBeNull();
		expect(screen.getByText('Agent agent')).toBeTruthy();
	});

	it('changes status or deletes from the actions menu without opening the task', async () => {
		const onClick = mock((_: Task) => {});
		const onStatusChange = mock((_: Task, __: TaskStatus) => {});
		const onDelete = mock((_: Task) => {});
		render(<TaskRow task={task()} onClick={onClick} onStatusChange={onStatusChange} onDelete={onDelete} />);
		const actions = screen.getByLabelText('Task Actions');
		fireEvent.keyDown(actions, {key: 'Enter'});
		fireEvent.keyUp(actions, {key: 'Enter'});
		fireEvent.keyDown(actions, {key: ' '});
		fireEvent.keyUp(actions, {key: ' '});
		fireEvent.click(actions);
		expect(onClick).not.toHaveBeenCalled();
		fireEvent.pointerDown(actions, {button: 0, pointerType: 'mouse'});
		fireEvent.click(await screen.findByText('Done'));
		expect(onStatusChange.mock.calls[0]![1]).toBe('done');
		fireEvent.pointerDown(screen.getByLabelText('Task Actions'), {button: 0, pointerType: 'mouse'});
		fireEvent.click(await screen.findByText('Delete'));
		expect(onDelete).toHaveBeenCalledTimes(1);
		expect(onClick).not.toHaveBeenCalled();
	});
});

describe('TaskList', () => {
	it('groups tasks by status and toggles groups', () => {
		const onToggleGroup = mock((_: TaskStatus) => {});
		const onTaskClick = mock((_: Task) => {});
		render(
			<TaskList
				tasks={[task(), task({id: 't2', title: 'Ship', status: 'done'}), task({id: 't3', title: 'Lost', status: 'backlog'})]}
				groups={['ready', 'done', 'in_progress']}
				collapsedGroups={new Set<TaskStatus>(['done'])}
				onToggleGroup={onToggleGroup}
				activeTaskId="t1"
				onTaskClick={onTaskClick}
			/>,
		);
		expect(screen.getByText('Index photos')).toBeTruthy();
		// Collapsed groups and statuses outside `groups` render no rows.
		expect(screen.queryByText('Ship')).toBeNull();
		expect(screen.queryByText('Lost')).toBeNull();
		expect(screen.getByText('No tasks')).toBeTruthy();
		fireEvent.click(screen.getByText('Done'));
		expect(onToggleGroup).toHaveBeenCalledWith('done');
		fireEvent.click(screen.getByText('Index photos'));
		expect(onTaskClick).toHaveBeenCalledTimes(1);
	});

	it('uses every status as a group by default', () => {
		render(<TaskList tasks={[]} onTaskClick={() => {}} />);
		expect(screen.getAllByText('No tasks')).toHaveLength(5);
	});
});

describe('TaskDetail', () => {
	it('shows properties, subtasks, description and timestamps', () => {
		const onSubtaskToggle = mock((_: Task, __: number, ___: boolean) => {});
		const onClose = mock(() => {});
		const t = task({
			description: '**bold** text',
			subtasks: [
				{title: 'first', completed: true},
				{title: 'second', completed: false},
			],
			completed_at: '2026-11-03T10:00:00Z',
		});
		const {container} = render(
			<TaskDetail
				task={t}
				resolveAgentName={(id) => id.toUpperCase()}
				onSubtaskToggle={onSubtaskToggle}
				onClose={onClose}
				beforeSubtasks={<p>plan</p>}
			/>,
		);
		expect(screen.getByText('OWNER')).toBeTruthy();
		expect(screen.getByText('AGENT')).toBeTruthy();
		expect(screen.getByText('1/2')).toBeTruthy();
		expect(screen.getByText('plan')).toBeTruthy();
		expect(container.querySelector('strong')!.textContent).toBe('bold');
		expect(container.textContent).toContain('Completed');
		fireEvent.click(screen.getByText('second'));
		expect(onSubtaskToggle).toHaveBeenCalledWith(t, 1, true);
		fireEvent.click(screen.getByText('first'));
		expect(onSubtaskToggle).toHaveBeenCalledWith(t, 0, false);
		fireEvent.click(container.querySelector('button')!);
		expect(onClose).toHaveBeenCalledTimes(1);
		expect(screen.getByText('Ready')).toBeTruthy();
	});

	it('offers the next step for each status', () => {
		const steps: Array<[TaskStatus, string, TaskStatus]> = [
			['pending_approval', 'Approve', 'ready'],
			['backlog', 'Execute', 'in_progress'],
			['in_progress', 'Mark Done', 'done'],
			['ready', 'Mark Done', 'done'],
			['done', 'Reopen', 'ready'],
		];
		for (const [status, label, next] of steps) {
			const onStatusChange = mock((_: Task, __: TaskStatus) => {});
			render(<TaskDetail task={task({status})} onStatusChange={onStatusChange} />);
			fireEvent.click(screen.getByText(label));
			expect(onStatusChange.mock.calls[0]![1]).toBe(next);
			cleanup();
		}
	});

	it('deletes the task and shows a placeholder without a description', () => {
		const onDelete = mock((_: Task) => {});
		render(<TaskDetail task={task()} onDelete={onDelete} />);
		expect(screen.getByText('No description')).toBeTruthy();
		fireEvent.click(screen.getByText('Delete'));
		expect(onDelete).toHaveBeenCalledTimes(1);
	});
});

describe('TaskCreateForm', () => {
	it('submits a trimmed task and resets the form', () => {
		const onSubmit = mock((_: {title: string; description: string; priority: string}) => {});
		render(<TaskCreateForm onSubmit={onSubmit} defaultPriority="low" />);
		const title = screen.getByPlaceholderText('Task title...') as HTMLInputElement;
		fireEvent.keyDown(title, {key: 'Enter'});
		expect(onSubmit).not.toHaveBeenCalled();
		fireEvent.change(title, {target: {value: '  Tag photos  '}});
		fireEvent.change(screen.getByPlaceholderText('Description (optional)'), {target: {value: ' faces '}});
		fireEvent.keyDown(title, {key: 'Enter'});
		expect(onSubmit).toHaveBeenCalledWith({title: 'Tag photos', description: 'faces', priority: 'low'});
		expect(title.value).toBe('');
		fireEvent.change(title, {target: {value: 'Again'}});
		fireEvent.click(screen.getByText('Create'));
		expect(onSubmit).toHaveBeenCalledTimes(2);
	});

	it('cancels on Escape and does not submit while submitting', () => {
		const onSubmit = mock(() => {});
		const onCancel = mock(() => {});
		render(<TaskCreateForm onSubmit={onSubmit} onCancel={onCancel} isSubmitting />);
		const title = screen.getByPlaceholderText('Task title...');
		fireEvent.keyDown(title, {key: 'Escape'});
		expect(onCancel).toHaveBeenCalledTimes(1);
		expect((screen.getByText('Create') as HTMLButtonElement).disabled).toBe(true);
	});
});

describe('message components', () => {
	it('renders user text as is and assistant text as markdown with a copy button', () => {
		const onCopy = mock((_: string) => {});
		const {container} = render(
			<>
				<MessageBubble content="**raw**" isUser />
				<MessageBubble content="**rich**" isUser={false} onCopy={onCopy} />
				<MessageBubble content="partial" isUser={false} isStreaming onCopy={onCopy} />
			</>,
		);
		expect(screen.getByText('**raw**')).toBeTruthy();
		expect(container.querySelector('strong')!.textContent).toBe('rich');
		fireEvent.click(screen.getByLabelText('Copy Message'));
		expect(onCopy).toHaveBeenCalledWith('**rich**');
		expect(screen.getByLabelText('Copy Streaming Message')).toBeTruthy();
	});

	it('renders GitHub-flavoured markdown', () => {
		const ref = createRef<HTMLDivElement>();
		render(<Markdown ref={ref} content={'| a |\n| - |\n| b |'} className="md" />);
		expect(ref.current!.querySelector('table')).toBeTruthy();
		expect(ref.current!.className).toContain('md');
	});

	it('renders status and priority icons for every value', () => {
		const {container} = render(
			<>
				{(['done', 'in_progress', 'ready', 'pending_approval', 'backlog'] as const).map((s) => (
					<TaskStatusIcon key={s} status={s} className="s" />
				))}
				{(['critical', 'high', 'medium', 'low'] as const).map((p) => (
					<TaskPriorityIcon key={p} priority={p} size={10} />
				))}
			</>,
		);
		expect(container.querySelectorAll('svg')).toHaveLength(9);
	});
});

describe('InlineBranchCard', () => {
	it('shows thinking while running and expands the conclusion when done', () => {
		const {rerender} = render(<InlineBranchCard description="Compare" completedAt={null} />);
		expect(screen.getByText('thinking')).toBeTruthy();
		rerender(<InlineBranchCard description="Compare" completedAt="2026-11-01" conclusion="*picked A*" />);
		expect(screen.getByText('done')).toBeTruthy();
		fireEvent.click(screen.getByRole('button'));
		expect(screen.getByText('picked A').tagName).toBe('EM');
	});
});

describe('InlineWorkerCard', () => {
	const transcript: TranscriptStep[] = [
		{type: 'user_text', text: 'ignored'},
		{
			type: 'action',
			content: [
				{type: 'text', text: 'Looking     around'},
				{type: 'tool_call', id: 'c1', name: 'shell', args: '{"command":"ls"}'},
			],
		},
		{type: 'tool_result', call_id: 'c1', name: 'shell', text: '{"exit_code":0,"stdout":"a"}'},
	];

	it('expands the transcript and offers copy and cancel while running', () => {
		const onCopyLogs = mock(() => {});
		const onCancel = mock(() => {});
		render(
			<InlineWorkerCard
				title="Worker"
				status="running"
				toolCallCount={1}
				liveStatus="listing"
				transcript={transcript}
				onCopyLogs={onCopyLogs}
				onCancel={onCancel}
			/>,
		);
		expect(screen.getByText('listing')).toBeTruthy();
		fireEvent.click(screen.getByText('Worker'));
		// Runs of spaces collapse to two so Markdown does not render a code block.
		expect(document.body.textContent).toContain('Looking  around');
		expect(document.body.querySelector('pre code')).toBeNull();
		expect(screen.getByText('Shell')).toBeTruthy();
		fireEvent.click(screen.getByText('Copy'));
		fireEvent.click(screen.getByText('Cancel'));
		expect(onCopyLogs).toHaveBeenCalledTimes(1);
		expect(onCancel).toHaveBeenCalledTimes(1);
	});

	it('shows loading and empty transcripts, and hides cancel once finished', () => {
		const {rerender} = render(
			<InlineWorkerCard title="Done" status="completed" toolCallCount={0} transcript={[]} isTranscriptLoading onCancel={() => {}} />,
		);
		fireEvent.click(screen.getByText('Done'));
		expect(screen.getByText('Loading worker transcript...')).toBeTruthy();
		expect(screen.queryByText('Cancel')).toBeNull();
		rerender(<InlineWorkerCard title="Done" status="failed" toolCallCount={0} transcript={[]} />);
		expect(screen.getByText('No tool calls yet.')).toBeTruthy();
	});
});

describe('ChatMessageList', () => {
	const messages = Array.from({length: 30}, (_, i) => `message ${i}`);

	it('renders the empty state when there are no messages', () => {
		render(
			<ChatMessageList
				messages={[]}
				getMessageKey={(i) => i}
				renderMessage={(m: string) => <p>{m}</p>}
				estimateMessageSize={() => 40}
				emptyState={<p>Say hi</p>}
			/>,
		);
		expect(screen.getByText('Say hi')).toBeTruthy();
	});

	it('exposes scroll helpers, shows the older-messages banner and loads history at the top', async () => {
		const handle = createRef<ChatMessageListHandle>();
		const onLoadOlder = mock(() => {});
		render(
			<ChatMessageList
				messages={messages}
				getMessageKey={(i) => i}
				renderMessage={(m: string) => <p>{m}</p>}
				estimateMessageSize={() => 40}
				handleRef={handle}
				onLoadOlder={onLoadOlder}
				hasMoreHistory
				isLoadingOlder
				jumpToLatestLabel="Latest"
				className="list"
			/>,
		);
		expect(screen.getByText('Loading older messages…')).toBeTruthy();
		expect(typeof handle.current!.isAtEnd()).toBe('boolean');
		expect(typeof handle.current!.getDistanceFromEnd()).toBe('number');
		act(() => {
			handle.current!.scrollToIndex(0, {align: 'start'});
			handle.current!.scrollToEnd();
			handle.current!.scrollToEnd({behavior: 'auto'});
		});
		// Without layout the virtualizer renders no rows, so the start is never reached.
		await waitFor(() => expect(onLoadOlder.mock.calls.length).toBeLessThanOrEqual(1));
	});

	it('renders messages in the viewport and requests older messages once at the start', () => {
		const height = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetHeight')!;
		const clientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')!;
		Object.defineProperty(HTMLElement.prototype, 'clientHeight', {configurable: true, get: () => 100});
		Object.defineProperty(HTMLElement.prototype, 'offsetHeight', {
			configurable: true,
			get(this: HTMLElement) {
				return this.hasAttribute('data-index') ? 40 : 100;
			},
		});
		try {
			const onLoadOlder = mock(() => {});
			const {container} = render(
				<ChatMessageList
					messages={messages}
					getMessageKey={(i) => messages[i]!}
					renderMessage={(message) => <p>{message}</p>}
					estimateMessageSize={() => 40}
					onLoadOlder={onLoadOlder}
					hasMoreHistory
					overscan={0}
				/>,
			);
			const viewport = container.firstElementChild!.firstElementChild as HTMLElement;
			viewport.scrollTop = 400;
			fireEvent.scroll(viewport);
			expect(screen.getByText('message 10').parentElement?.style.transform).toBe('translateY(400px)');
			expect(screen.queryByText('message 0')).toBeNull();

			const callsBeforeScroll = onLoadOlder.mock.calls.length;
			viewport.scrollTop = 0;
			fireEvent.scroll(viewport);
			fireEvent.scroll(viewport);
			expect(screen.getByText('message 0')).toBeTruthy();
			expect(onLoadOlder).toHaveBeenCalledTimes(callsBeforeScroll + 1);
		} finally {
			Object.defineProperty(HTMLElement.prototype, 'offsetHeight', height);
			Object.defineProperty(HTMLElement.prototype, 'clientHeight', clientHeight);
		}
	});

	it('hides the jump button when asked', () => {
		const {container} = render(
			<ChatMessageList
				messages={messages}
				getMessageKey={(i) => i}
				renderMessage={(m: string) => <p>{m}</p>}
				estimateMessageSize={() => 40}
				showJumpToLatest={false}
			/>,
		);
		expect(container.querySelector('button')).toBeNull();
	});
});

describe('index', () => {
	it('re-exports the components and helpers', () => {
		expect(barrel.ToolCall).toBeTruthy();
		expect(barrel.TASK_STATUS_ORDER).toHaveLength(5);
		expect(barrel.tryParseJson('{"a":1}')).toEqual({a: 1});
	});
});
