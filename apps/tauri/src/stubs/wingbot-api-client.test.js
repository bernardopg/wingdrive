import {describe, expect, test} from 'bun:test';
import {apiClient} from './wingbot-api-client.ts';

describe('Wingbot fallback client', () => {
	test('rejects mutations instead of reporting false success', async () => {
		const mutations = [
			apiClient.ttsGenerate('hello', {
				agentId: 'main',
				profileId: 'test'
			}),
			apiClient.webChatSendAudio('main', 'test', new Blob()),
			apiClient.updateTask(1, {status: 'completed'}),
			apiClient.deleteTask(1),
			apiClient.cancelProcess({
				channelId: 'test',
				processType: 'worker',
				processId: 'test'
			}),
			apiClient.createPortalConversation({agentId: 'main'}),
			apiClient.portalSend({
				agentId: 'main',
				sessionId: 'test',
				senderName: 'test',
				message: 'hello'
			})
		];

		const results = await Promise.allSettled(mutations);
		expect(results).toHaveLength(7);
		for (const result of results) {
			expect(result.status).toBe('rejected');
			expect(String(result.reason)).toContain('Wingbot is unavailable');
		}
	});
});

test('fallback reads remain empty and never enable a live event endpoint', async () => {
	const {setServerUrl, getEventsUrl} = await import('./wingbot-api-client.ts');
	setServerUrl('http://127.0.0.1:19898');
	expect(getEventsUrl()).toBe('');
	expect(await apiClient.ttsProfiles('main')).toEqual([]);
	expect(await apiClient.listTasks('main')).toEqual({tasks: []});
	expect(await apiClient.listWorkers({agentId: 'main'})).toEqual({workers: []});
	expect(await apiClient.workerDetail('main', 'worker')).toMatchObject({
		transcript: [],
		completed_at: null
	});
	expect(await apiClient.channelMessages('chat')).toEqual({items: []});
	expect(await apiClient.listPortalConversations('main')).toEqual({conversations: []});
	expect(await apiClient.portalHistory('main', 'chat')).toEqual({
		messages: [],
		has_more: false
	});
});
