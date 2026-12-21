import {afterEach, beforeEach, expect, mock, test} from 'bun:test';
import {act, button, cleanup, click, fakeDaemon, fakePlatform, mount, settle, type, waitFor, waitForText} from '../__tests__/harness';
import type {apiClient as api, PortalConversationResponse, PortalConversationSummary} from '@wingbot/api-client';
import type {useWingbotEventSource} from './useWingbotEventSource';
import {useQuery} from '@tanstack/react-query';

type Events = Parameters<typeof useWingbotEventSource>[1];
const {MemoryRouter, Route, Routes, useLocation} = await import('react-router');
const {queryClient} = await import('@wingdrive/ts-client/hooks');
const availableFlag = process.env.VITE_WINGBOT_AVAILABLE;
const conversation: PortalConversationSummary = {
	id: 'portal:chat:archive', title: 'Archive notes', message_count: 0, last_message_preview: null,
	created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T00:00:00Z'
};
const path = `/wingbot/chat/conversation/${conversation.id}`;
const timelineKey = ['wingbot', 'channel-timeline', conversation.id];
const create = mock<typeof api.createPortalConversation>(async () => ({conversation, messages: []} satisfies PortalConversationResponse));
const send = mock<typeof api.portalSend>(async () => ({ok: true}));
const list = mock<typeof api.listPortalConversations>(async () => ({conversations: [conversation]}));
const history = mock<typeof api.portalHistory>(async () => ({messages: [], has_more: false}));
const showWindow = mock(async (_window: unknown) => {});
let events: Events;

mock.module('@wingbot/api-client', () => ({
	apiClient: {createPortalConversation: create, portalSend: send, listPortalConversations: list, portalHistory: history},
	getEventsUrl: () => 'http://wingbot.test/events',
	setServerUrl: () => {}
}));
mock.module('./useWingbotEventSource', () => ({
	useWingbotEventSource: (_url: string, options: Events) => {
		events = options;
		return {connectionState: 'connected'};
	}
}));

const {WingbotProvider, useWingbot} = await import('./WingbotContext');

beforeEach(() => {process.env.VITE_WINGBOT_AVAILABLE = 'true';});
afterEach(() => {
	cleanup();
	if (availableFlag === undefined) delete process.env.VITE_WINGBOT_AVAILABLE;
	else process.env.VITE_WINGBOT_AVAILABLE = availableFlag;
	for (const fn of [create, send, list, history, showWindow]) fn.mockClear();
});

function ConversationControls() {
	const bot = useWingbot();
	const location = useLocation();
	const timeline = useQuery({
		queryKey: timelineKey,
		queryFn: async () => ({items: [] as Awaited<ReturnType<typeof api.channelMessages>>['items'], has_more: false}),
		enabled: location.pathname === path,
	});
	return (
		<>
			<p>{location.pathname}</p>
			<p>{bot.currentAgent.name}</p>
			<p>{bot.isTyping ? 'Typing' : 'Idle'}</p>
			<p>{bot.streamingAssistantText}</p>
			<p>{bot.getConversationById(conversation.id)?.title}</p>
			<output data-timeline>{timeline.data?.items.length ?? 0} messages</output>
			<input aria-label="Message" value={bot.draft} onChange={event => bot.setDraft(event.target.value)} />
			<button onClick={() => void bot.handleSendMessage()}>Send</button>
			<button onClick={bot.navigateToChat}>New chat</button>
			<button onClick={bot.openVoiceOverlay}>Voice</button>
		</>
	);
}

function open(initialPath = '/wingbot/chat',enabled=true, library:string|null='library-1') {
	const content = <WingbotProvider><ConversationControls /></WingbotProvider>;
	return mount(
		<MemoryRouter initialEntries={[initialPath]}>
			<Routes>
				<Route path="/wingbot/chat" element={content} />
				<Route path="/wingbot/chat/conversation/*" element={content} />
			</Routes>
		</MemoryRouter>,
		{platform: fakePlatform({showWindow}),daemon:fakeDaemon({'query:config.app.get':{wingbot:{enabled,base_url:'http://127.0.0.1:19898'}}},library)}
	);
}

test('shows an unavailable notice without contacting Wingbot when the runtime is absent', async () => {
	delete process.env.VITE_WINGBOT_AVAILABLE;
	const view = await open();
	expect(view.text()).toContain('Wingbot unavailable');
	expect(list).not.toHaveBeenCalled();
});

test('creates a conversation only when a nonblank message is sent and clears the draft', async () => {
	const view = await open();
	await waitForText('Archive notes');
	const draft = view.host.querySelector('input')!;
	await waitForText('Archive notes');
	await type(draft, '  ');
	await click(button('Send'));
	expect(create).not.toHaveBeenCalled();
	expect(send).not.toHaveBeenCalled();

	await type(draft, '  Where is the backup?  ');
	await click(button('Send'));
	await waitForText(path);
	await waitFor(() => view.host.querySelector('input')?.value === '', 'the cleared message');
	expect(create).toHaveBeenCalledWith({agentId: 'main', title: null});
	expect(send).toHaveBeenCalledWith({
		agentId: 'main', sessionId: conversation.id, senderName: 'Star', message: 'Where is the backup?'
	});
	expect(history).toHaveBeenCalledWith('main', conversation.id, 200);
	await click(button('Voice'));
	expect(showWindow).toHaveBeenCalledWith({type: 'VoiceOverlay'});
	await click(button('New chat'));
	expect(view.text()).not.toContain(path);
}, 15_000);

test('keeps partial replies until the matching final event reaches the conversation timeline', async () => {
	const view = await open(path);
	await waitFor(() => queryClient.getQueryData(timelineKey), 'the conversation timeline');
	const event = {agent_id: 'main', channel_id: conversation.id};
	async function emit(name: string, fields: Record<string, unknown>) {
		await act(async () => events.handlers[name]?.({...event, ...fields}));
		await settle(2);
	}
	await emit('outbound_message_delta', {channel_id: 'another-chat', aggregated_text: 'Unrelated'});
	expect(view.text()).not.toContain('Unrelated');
	await emit('inbound_message', {text: 'Where is the backup?', sender_id: 'user'});
	await emit('outbound_message_delta', {aggregated_text: 'The backup'});
	await waitForText('Typing');
	await emit('typing_state', {is_typing: false});
	await waitForText('Idle');
	expect(view.text()).toContain('The backup');
	await emit('outbound_message', {text: 'The backup is on Archive.'});
	expect(view.text()).not.toContain('The backup');
	expect(queryClient.getQueryData(timelineKey)).toMatchObject({
		items: [
			{role: 'user', content: 'Where is the backup?', sender_id: 'user'},
			{role: 'assistant', content: 'The backup is on Archive.', sender_id: 'main'}
		]
	});
	expect(view.host.querySelector('[data-timeline]')?.textContent).toBe('2 messages');
	expect(events.enabled).toBe(true);
	const listed = list.mock.calls.length;
	await act(async () => events.onReconnect?.());
	await waitFor(() => list.mock.calls.length > listed, 'the history refresh after reconnect');
}, 15_000);

test('disabled Wingbot never contacts the service',async()=>{
 await open(undefined,false);
 await waitForText('Enable Wingbot');
 expect(list).not.toHaveBeenCalled();
 expect(send).not.toHaveBeenCalled();
});
test('an offline service exposes only recovery controls',async()=>{
 list.mockRejectedValueOnce(new Error('offline'));
 const view=await open();
 await waitForText('Start the local Wingbot service');
 expect(view.host.querySelector('input')).toBeNull();
 expect(send).not.toHaveBeenCalled();
 await click(button('Retry'));
 await waitForText('Archive notes');
});

test('Wingbot waits for a library before checking the runtime', async()=>{
 await open(undefined,true,null);
 await waitForText('Open a library');
 expect(list).not.toHaveBeenCalled();
 expect(send).not.toHaveBeenCalled();
});
