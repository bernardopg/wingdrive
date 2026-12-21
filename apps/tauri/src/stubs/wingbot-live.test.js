import {existsSync} from 'node:fs';
import {fileURLToPath} from 'node:url';
import {expect, test} from 'bun:test';

const entry = fileURLToPath(
	new URL(
		'../../../../../wingbot/packages/api-client/src/index.ts',
		import.meta.url
	)
);
test.skipIf(!existsSync(entry) || process.env.WINGBOT_LIVE !== '1')(
	'local Wingbot serves conversation and task lists without writing',
	async () => {
		const {apiClient, setServerUrl} = await import(entry);
		setServerUrl('http://127.0.0.1:19898');
		const {conversations} = await apiClient.listPortalConversations(
			'main',
			false,
			10
		);
		const {tasks} = await apiClient.listTasks('main', 10);
		expect(Array.isArray(conversations)).toBe(true);
		expect(Array.isArray(tasks)).toBe(true);
		for (const item of conversations) expect(typeof item.id).toBe('string');
		for (const task of tasks)
			expect(typeof task.task_number).toBe('number');
	}
);
