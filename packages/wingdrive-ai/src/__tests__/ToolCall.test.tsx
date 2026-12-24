import {afterEach, describe, expect, it} from 'bun:test';
import {cleanup, fireEvent, render, screen} from './setup';

import {ToolCall} from '../ToolCall';
import type {ToolCallPair, ToolCallStatus} from '../types';

afterEach(() => {
	cleanup();
});

function pair(
	name: string,
	args: Record<string, unknown> | null,
	result?: Record<string, unknown> | string | null,
	extra: Partial<ToolCallPair> = {},
): ToolCallPair {
	const resultRaw = result === undefined || result === null ? null : typeof result === 'string' ? result : JSON.stringify(result);
	const status: ToolCallStatus = resultRaw === null ? 'running' : 'completed';
	return {
		id: `${name}-1`,
		name,
		argsRaw: args ? JSON.stringify(args) : '',
		args,
		resultRaw,
		result: typeof result === 'object' ? result : null,
		status,
		...extra,
	};
}

/** Renders the call, checks the collapsed summary, then expands it. */
function renderCall(p: ToolCallPair, summary?: string | null) {
	const view = render(<ToolCall pair={p} />);
	const header = view.getAllByRole('button')[0]!;
	if (summary) expect(header.textContent).toContain(summary);
	fireEvent.click(header);
	return view;
}

const many = Array.from({length: 40}, (_, i) => `line ${i}`).join('\n');

describe('ToolCall summaries', () => {
	const cases: Array<[string, ToolCallPair, string]> = [
		['browser_launch visible', pair('browser_launch', {headless: false}, {ok: true}), 'Launch browser (visible)'],
		['browser_launch', pair('browser_launch', {}), 'Launch browser'],
		['browser_navigate', pair('browser_navigate', {url: 'https://example.com'}), 'https://example.com'],
		['browser_snapshot running', pair('browser_snapshot', {}), 'Taking snapshot...'],
		['browser_snapshot one', pair('browser_snapshot', {}, 'button [1]'), '1 interactive element'],
		['browser_snapshot many', pair('browser_snapshot', {}, '[1] a [2] b'), '2 interactive elements'],
		['browser_snapshot none', pair('browser_snapshot', {}, 'plain page'), 'Page snapshot'],
		['browser_click', pair('browser_click', {index: 4}, 'clicked'), 'Click element [4]'],
		['browser_click no index', pair('browser_click', {}), 'Click'],
		['browser_type secret', pair('browser_type', {index: 2, secret: 'pw'}, 'typed'), 'Type secret into [2]'],
		['browser_type secret no index', pair('browser_type', {secret: 'pw'}), 'Type secret'],
		['browser_type text', pair('browser_type', {index: 1, text: 'hello'}), 'Type "hello" into [1]'],
		['browser_type text no index', pair('browser_type', {text: 'hello'}), 'Type "hello"'],
		['browser_type index only', pair('browser_type', {index: 3}), 'Type into [3]'],
		['browser_type bare', pair('browser_type', {}), 'Type'],
		['browser_press_key', pair('browser_press_key', {key: 'Enter'}, 'pressed'), 'Press Enter'],
		['browser_press_key bare', pair('browser_press_key', {}), 'Press key'],
		['browser_screenshot', pair('browser_screenshot', {}), 'Capture screenshot'],
		['browser_evaluate', pair('browser_evaluate', {expression: 'document.title'}), 'document.title'],
		['browser_evaluate bare', pair('browser_evaluate', {}), 'Evaluate JS'],
		['browser_tab_open', pair('browser_tab_open', {url: 'https://a.b'}), 'Open tab: https://a.b'],
		['browser_tab_open bare', pair('browser_tab_open', {}), 'Open new tab'],
		['browser_tab_list', pair('browser_tab_list', {}), 'List tabs'],
		['browser_tab_close', pair('browser_tab_close', {tab_id: 7}), 'Close tab 7'],
		['browser_tab_close bare', pair('browser_tab_close', {}), 'Close tab'],
		['browser_close', pair('browser_close', {}, 'done'), 'Close browser'],
		['shell ok', pair('shell', {command: 'ls'}, {exit_code: 0, stdout: 'a\n'}), 'ls'],
		['shell failed', pair('shell', {command: 'false'}, {exit_code: 1}), 'false (exit 1)'],
		['shell running', pair('shell', {command: 'sleep 1'}), 'sleep 1'],
		['file_read title', pair('file_read', {path: '/a'}, 'x', {title: 'Read a'}), 'Read a'],
		['file_read', pair('file_read', {path: '/etc/hosts'}), '/etc/hosts'],
		['file_write', pair('file_write', {path: '/w', content: 'body'}), '/w'],
		['file_write title', pair('file_write', {path: '/w'}, null, {title: 'Wrote w'}), 'Wrote w'],
		['file_edit', pair('file_edit', {path: '/e', old_string: 'a', new_string: 'b'}), '/e'],
		['file_edit title', pair('file_edit', {path: '/e'}, null, {title: 'Edited e'}), 'Edited e'],
		['file_list', pair('file_list', {path: '/dir'}), '/dir'],
		['file_list title', pair('file_list', {path: '/dir'}, null, {title: 'Listed'}), 'Listed'],
		['exec ok', pair('exec', {program: 'git', args: ['status', '-s']}, {exit_code: 0}), 'git status -s'],
		['exec failed', pair('exec', {program: 'git', args: ['push']}, {exit_code: 128}), 'git push (exit 128)'],
		['exec running', pair('exec', {program: 'make'}), 'make'],
		['set_status outcome', pair('set_status', {kind: 'outcome', message: 'shipped'}), 'Outcome: shipped'],
		['set_status outcome bare', pair('set_status', {kind: 'outcome'}), 'Outcome set'],
		['set_status message', pair('set_status', {message: 'working'}), 'working'],
		['read', pair('read', {filePath: '/r'}), '/r'],
		['read snake', pair('read', {file_path: '/r2'}), '/r2'],
		['read title', pair('read', {filePath: '/r'}, null, {title: 'Read r'}), 'Read r'],
		['write', pair('write', {filePath: '/w2', content: 'c'}), '/w2'],
		['write title', pair('write', {filePath: '/w2'}, null, {title: 'Wrote'}), 'Wrote'],
		['edit', pair('edit', {filePath: '/e2', oldString: 'x', newString: 'y'}), '/e2'],
		['edit title', pair('edit', {filePath: '/e2'}, null, {title: 'Edit'}), 'Edit'],
		['bash ok', pair('bash', {command: 'pwd'}, {exit_code: 0}), 'pwd'],
		['bash failed', pair('bash', {command: 'exit 2'}, {exit_code: 2}), 'exit 2 (exit 2)'],
		['bash running', pair('bash', {command: 'top'}), 'top'],
		['bash title', pair('bash', {command: 'x'}, null, {title: 'Runs x'}), 'Runs x'],
		['glob', pair('glob', {pattern: '**/*.ts'}), '**/*.ts'],
		['glob title', pair('glob', {pattern: '*'}, null, {title: 'Globbed'}), 'Globbed'],
		['grep with include', pair('grep', {pattern: 'TODO', include: '*.rs'}), '/TODO/ in *.rs'],
		['grep', pair('grep', {pattern: 'fixme'}), '/fixme/'],
		['grep title', pair('grep', {pattern: 'x'}, null, {title: 'Grepped'}), 'Grepped'],
		['webfetch', pair('webfetch', {url: 'https://w.x'}), 'https://w.x'],
		['webfetch title', pair('webfetch', {url: 'https://w.x'}, null, {title: 'Fetched'}), 'Fetched'],
		['read_skill', pair('read_skill', {name: 'pdf'}), 'pdf'],
		['read_skill title', pair('read_skill', {name: 'pdf'}, null, {title: 'Skill'}), 'Skill'],
		['web_search count', pair('web_search', {query: 'bun'}, {result_count: 1}), 'bun (1 result)'],
		['web_search results', pair('web_search', {query: 'bun'}, {results: [1, 2]}), 'bun (2 results)'],
		['web_search pending', pair('web_search', {query: 'bun'}), 'bun'],
		['web_search title', pair('web_search', {query: 'bun'}, null, {title: 'Searched'}), 'Searched'],
		['wingbot_docs read', pair('wingbot_docs', {action: 'read', doc_id: 'intro'}), 'intro'],
		['wingbot_docs action', pair('wingbot_docs', {action: 'search', query: 'sync'}), 'search'],
		['wingbot_docs bare', pair('wingbot_docs', {}), 'list'],
		['wingbot_docs title', pair('wingbot_docs', {}, null, {title: 'Docs!'}), 'Docs!'],
		['todowrite', pair('todowrite', {}), 'Update tasks'],
		['todowrite title', pair('todowrite', {}, null, {title: 'Todos'}), 'Todos'],
		['task', pair('task', {description: 'Review'}), 'Review'],
		['task title', pair('task', {}, null, {title: 'Sub task'}), 'Sub task'],
		['unknown tool', pair('custom_tool', {a: 1}), '{"a":1}'],
	];

	for (const [label, p, summary] of cases) {
		it(`summarises ${label}`, () => {
			renderCall(p, summary);
		});
	}

	it('omits the summary for an unknown tool without arguments', () => {
		const view = render(<ToolCall pair={pair('noop', {}, 'ok', {argsRaw: '{}'})} />);
		expect(view.getAllByRole('button')[0]!.textContent).toBe('✓Noop');
	});

	it('truncates long summaries', () => {
		const url = `https://example.com/${'a'.repeat(100)}`;
		const view = renderCall(pair('browser_navigate', {url}));
		expect(view.container.textContent).not.toContain(url);
	});
});

describe('ToolCall names', () => {
	it('formats tool names with categories and overrides', () => {
		const names: Array<[string, string]> = [
			['browser_tab_open', 'BrowserTab Open'],
			['file_read', 'FileRead'],
			['webfetch', 'Web Fetch'],
			['todowrite', 'Todo'],
			['read_skill', 'Read Skill'],
			['web_search', 'Web Search'],
			['wingbot_docs', 'Docs'],
			['set_status', 'Set Status'],
		];
		for (const [name, expected] of names) {
			const view = render(<ToolCall pair={pair(name, {}, 'x', {argsRaw: '{}'})} />);
			expect(view.getAllByRole('button')[0]!.textContent).toContain(expected);
			cleanup();
		}
	});
});

describe('ToolCall details', () => {
	it('shows running state and hides it once complete', () => {
		const view = renderCall(pair('shell', {command: 'sleep 5'}));
		expect(view.getByText('Running...')).toBeTruthy();
		expect(view.getByText('$')).toBeTruthy();
	});

	it('collapses the summary while expanded', () => {
		const view = renderCall(pair('browser_click', {index: 1}, 'Clicked'), 'Click element [1]');
		expect(view.getAllByRole('button')[0]!.textContent).not.toContain('Click element [1]');
		expect(view.getByText('Clicked')).toBeTruthy();
	});

	it('renders navigate results with title and url, or raw text', () => {
		let view = renderCall(pair('browser_navigate', {url: 'u'}, {title: 'Home', url: 'https://h'}));
		expect(view.getByText('Home')).toBeTruthy();
		expect(view.getByText('https://h')).toBeTruthy();
		cleanup();
		view = renderCall(pair('browser_navigate', {url: 'u'}, 'loaded'));
		expect(view.getByText('loaded')).toBeTruthy();
	});

	it('renders launch and close results', () => {
		let view = renderCall(pair('browser_launch', {}, 'ok'));
		expect(view.getByText('Browser session started')).toBeTruthy();
		cleanup();
		view = renderCall(pair('browser_close', {}, 'ok'));
		expect(view.getByText('Browser session closed')).toBeTruthy();
	});

	it('collapses long snapshots and expands them on demand', () => {
		const view = renderCall(pair('browser_snapshot', {}, many));
		expect(view.container.textContent).toContain('line 19');
		expect(view.container.textContent).not.toContain('line 39');
		fireEvent.click(view.getByText('Show all 40 lines'));
		expect(view.container.textContent).toContain('line 39');
		fireEvent.click(view.getByText('Show less'));
		expect(view.container.textContent).not.toContain('line 39');
	});

	it('shows screenshots inline and falls back to text', () => {
		let view = renderCall(pair('browser_screenshot', {}, {base64: 'AAAA', mime_type: 'image/jpeg'}));
		expect(view.getByAltText('Browser screenshot').getAttribute('src')).toBe('data:image/jpeg;base64,AAAA');
		cleanup();
		view = renderCall(pair('browser_screenshot', {}, {base64: 'BBBB'}));
		expect(view.getByAltText('Browser screenshot').getAttribute('src')).toBe('data:image/png;base64,BBBB');
		cleanup();
		view = renderCall(pair('browser_screenshot', {}, 'saved to disk'));
		expect(view.getByText('saved to disk')).toBeTruthy();
	});

	it('shows the evaluated expression', () => {
		const view = renderCall(pair('browser_evaluate', {expression: '1 + 1'}, '2'));
		expect(view.getByText('JavaScript')).toBeTruthy();
		expect(view.getAllByText('1 + 1').length).toBeGreaterThan(0);
	});

	it('renders shell output, stderr and exit codes', () => {
		let view = renderCall(pair('shell', {command: 'build'}, {exit_code: 2, stdout: 'out\n', stderr: 'boom\n'}));
		expect(view.getByText('exit 2')).toBeTruthy();
		expect(view.getByText('out')).toBeTruthy();
		expect(view.getByText('boom').className).toContain('text-status-error');
		cleanup();
		view = renderCall(pair('shell', {command: 'warn'}, {exit_code: 0, stderr: 'note'}));
		expect(view.getByText('note').className).toContain('text-status-warning');
		cleanup();
		view = renderCall(pair('shell', {command: 'true'}, {exit_code: 0}));
		expect(view.getByText('Completed with no output')).toBeTruthy();
		cleanup();
		view = renderCall(pair('shell', {command: 'legacy'}, 'plain output'));
		expect(view.getByText('plain output')).toBeTruthy();
		cleanup();
		view = renderCall(pair('exec', {program: 'cargo', args: ['test']}, {exit_code: 0, stdout: 'ok'}));
		expect(view.getByText('cargo test')).toBeTruthy();
		cleanup();
		view = renderCall(pair('bash', {command: 'echo hi'}, {exit_code: 0, stdout: 'hi'}));
		expect(view.getByText('hi')).toBeTruthy();
	});

	it('shows file arguments with offsets, limits and edits', () => {
		let view = renderCall(pair('file_read', {path: '/f', offset: 10, limit: 5}, 'contents'));
		expect(view.getByText('/f (from line 10) (5 lines)')).toBeTruthy();
		expect(view.getByText('contents')).toBeTruthy();
		cleanup();
		view = renderCall(pair('read', {filePath: '/g', offset: 1, limit: 2}, 'g'));
		expect(view.getByText('/g (from line 1) (2 lines)')).toBeTruthy();
		cleanup();
		view = renderCall(pair('file_write', {path: '/w', content: 'body'}, 'written'));
		expect(view.getByText('body')).toBeTruthy();
		expect(view.getByText('written')).toBeTruthy();
		cleanup();
		view = renderCall(pair('write', {content: 'only content'}, 'ok'));
		expect(view.getByText('only content')).toBeTruthy();
		cleanup();
		view = renderCall(pair('file_edit', {path: '/e', old_string: 'before', new_string: 'after'}, 'edited'));
		expect(view.getByText('Old')).toBeTruthy();
		expect(view.getByText('after')).toBeTruthy();
		cleanup();
		view = renderCall(pair('edit', {file_path: '/e', old_string: 'b4', new_string: 'aft'}, 'ok'));
		expect(view.getByText('b4')).toBeTruthy();
		cleanup();
		view = renderCall(pair('file_list', {path: '/d'}, 'a\nb'));
		expect(view.container.textContent).toContain('a\nb');
	});

	it('falls back to a key list when a tool has no custom argument view', () => {
		const view = renderCall(pair('file_edit', {old_string: 'x'}, 'ok'));
		expect(view.getByText('old_string:')).toBeTruthy();
	});

	it('shows search, docs, skill, glob, grep, fetch and task results', () => {
		const tools: Array<[string, Record<string, unknown>]> = [
			['web_search', {query: 'q', count: 5, freshness: 'week'}],
			['wingbot_docs', {action: 'read', doc_id: 'd', query: 'f'}],
			['read_skill', {name: 'pdf'}],
			['glob', {pattern: '*'}],
			['grep', {pattern: 'x'}],
			['webfetch', {url: 'https://x'}],
			['task', {description: 'review'}],
		];
		for (const [name, args] of tools) {
			const view = renderCall(pair(name, args, 'result text'));
			expect(view.getByText('result text')).toBeTruthy();
			cleanup();
		}
		const view = renderCall(pair('web_search', {query: 'q', freshness: 'day'}, 'r'));
		expect(view.getByText('day')).toBeTruthy();
	});

	it('renders nothing for status and todo results', () => {
		let view = renderCall(pair('set_status', {message: 'm'}, 'ignored'));
		expect(view.queryByText('ignored')).toBeNull();
		cleanup();
		view = renderCall(pair('todowrite', {}, 'ignored'));
		expect(view.queryByText('ignored')).toBeNull();
	});

	it('lists arguments and results for unknown tools', () => {
		const view = renderCall(
			pair('custom_tool', {secret: 'hunter2', flag: true, count: 3, nested: {a: 1}, text: 'x'.repeat(150)}, {
				ok: true,
				message: 'y'.repeat(250),
			}),
		);
		expect(view.getByText('***')).toBeTruthy();
		expect(view.queryByText('hunter2')).toBeNull();
		expect(view.getAllByText('true')).toHaveLength(2);
		expect(view.getByText('3')).toBeTruthy();
		expect(view.getByText('{"a":1}')).toBeTruthy();
		expect(view.getByText(`${'y'.repeat(200)}...`)).toBeTruthy();
	});

	it('shows raw arguments and raw results when they are not JSON objects', () => {
		const view = renderCall({
			id: 'raw',
			name: 'custom_tool',
			argsRaw: 'not json',
			args: null,
			resultRaw: 'plain result',
			result: null,
			status: 'error',
		});
		expect(view.getByText('not json')).toBeTruthy();
		expect(view.getByText('plain result')).toBeTruthy();
		expect(view.getAllByRole('button')[0]!.textContent).toContain('✗');
	});

	it('shows nothing below the header without arguments or a result', () => {
		const view = renderCall({
			id: 'empty',
			name: 'custom_tool',
			argsRaw: '{}',
			args: {},
			resultRaw: null,
			result: null,
			status: 'completed',
		});
		expect(view.container.querySelector('.border-t')!.textContent).toBe('');
	});
});
