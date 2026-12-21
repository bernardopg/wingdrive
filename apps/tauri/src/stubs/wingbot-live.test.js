import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {expect, test} from 'bun:test';

const entry = fileURLToPath(
	new URL(
		'../../../../../wingbot/packages/api-client/src/index.ts',
		import.meta.url
	)
);

// Report the failing field without printing private conversation or task data.
function requireField(valid, field) {
	if (!valid) throw new Error(`Invalid Wingbot response at ${field}`);
}

function checkLists({conversations}, {tasks}) {
	for (const [name, rows] of Object.entries({conversations, tasks})) {
		requireField(Array.isArray(rows), name);
		if (!rows.length)
			throw new Error(`Seed main with at least one item in ${name}`);
		const ids = new Set();
		for (const [index, row] of rows.entries()) {
			const path = `${name}[${index}]`;
			requireField(
				typeof row?.id === 'string' &&
					row.id.trim() &&
					!ids.has(row.id),
				path + '.id'
			);
			ids.add(row.id);
			requireField(typeof row.title === 'string', path + '.title');
			if (name === 'tasks') {
				requireField(
					Number.isSafeInteger(row.task_number),
					path + '.task_number'
				);
				requireField(typeof row.status === 'string', path + '.status');
				requireField(Array.isArray(row.subtasks), path + '.subtasks');
			} else {
				requireField(
					Number.isSafeInteger(row.message_count) &&
						row.message_count >= 0,
					path + '.message_count'
				);
			}
		}
	}
}

test('the live probe rejects empty fallback lists and incompatible records', () => {
	const conversation = {id: 'c', title: 'example', message_count: 0};
	const task = {
		id: 't',
		title: 'example',
		task_number: 1,
		status: 'open',
		subtasks: []
	};
	const check = (conversations, tasks) =>
		checkLists({conversations}, {tasks});
	check([conversation], [task]);
	expect(() => check([], [])).toThrow('Seed main');
	expect(() => check([conversation], [])).toThrow('Seed main');
	expect(() => check([conversation, conversation], [task])).toThrow(
		'conversations[1].id'
	);
	expect(() => check([{...conversation, message_count: -1}], [task])).toThrow(
		'message_count'
	);
	expect(() => check([conversation], [{...task, task_number: '1'}])).toThrow(
		'task_number'
	);
});

test.skipIf(process.env.WINGBOT_LIVE !== '1')(
	'local Wingbot serves conversation and task lists without writing',
	async () => {
		if (!existsSync(entry))
			throw new Error(
				'Missing private Wingbot client in ../wingbot/packages/api-client'
			);
		const {apiClient, setServerUrl} = await import(entry);
		setServerUrl('http://127.0.0.1:19898');
		checkLists(
			await apiClient.listPortalConversations('main', false, 10),
			await apiClient.listTasks('main', 10)
		);
	},
	15000
);
