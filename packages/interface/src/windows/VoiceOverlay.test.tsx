import {afterEach, beforeEach, describe, expect, mock, test} from 'bun:test';
import {act, button, cleanup, click, fakeLayout, fakePlatform, mount, waitForText} from '../__tests__/harness';
import type {TtsProfile} from '@wingbot/api-client';
import type {RecordingState} from '../hooks/useAudioRecorder';
import {useState} from 'react';

const profile: TtsProfile = {id: 'voice-1', name: 'Studio voice', voice_id: 'studio', language: 'en'};
const recording = new Blob(['recorded test audio'], {type: 'audio/webm'});
const start = mock(async () => {});
const sendAudio = mock(async (_agent: string, _session: string, _audio: Blob) => new Response(null, {status: 202}));
const profiles = mock(async (_agent: string) => [profile]);
const stop = mock(() => {});
const speak = mock((_text: string, _agent?: string, _profile?: string) => Promise.resolve());
let audio: Blob | null;

mock.module('@wingbot/api-client', () => ({
	apiClient: {ttsProfiles: profiles, webChatSendAudio: sendAudio},
	getEventsUrl: () => 'http://voice.test/events',
	setServerUrl: () => {}
}));
mock.module('../hooks/useAudioRecorder', () => ({
	useAudioRecorder() {
		const [state, setState] = useState<RecordingState>('idle');
		return {
			state,
			startRecording: async () => {
				setState('recording');
				await start();
			},
			stopRecording: async () => {
				setState('idle');
				return audio;
			},
			audioLevel: 0.4,
			spectrumLevels: [0.1, 0.3, 0.6]
		};
	}
}));
mock.module('../hooks/useTtsPlayback', () => ({
	useTtsPlayback: () => ({speak, stop, playbackLevel: 0.5, spectrumLevels: [0.1, 0.4, 0.7]})
}));

class VoiceEvents extends EventTarget {
	static current: VoiceEvents;
	onopen: (() => void) | null = null;
	onerror: (() => void) | null = null;
	close = mock(() => {});

	constructor(readonly url: string) {
		super();
		VoiceEvents.current = this;
	}
}

const OriginalEventSource = globalThis.EventSource;
const {VoiceOverlay} = await import('./VoiceOverlay');
let restoreLayout: () => void;

beforeEach(() => {
	restoreLayout = fakeLayout(520, 93);
	globalThis.EventSource = VoiceEvents as unknown as typeof EventSource;
	audio = recording;
	localStorage.clear();
	for (const fn of [start, sendAudio, profiles, stop, speak]) fn.mockClear();
});
afterEach(() => {
	cleanup();
	restoreLayout();
	globalThis.EventSource = OriginalEventSource;
	localStorage.clear();
});

async function shortcut(type: 'keydown' | 'keyup') {
	const event = new KeyboardEvent(type, {code: 'Space', altKey: true, shiftKey: true, cancelable: true});
	await act(async () => window.dispatchEvent(event));
	expect(event.defaultPrevented).toBe(true);
}

async function emit(type: string, data: Record<string, unknown>) {
	await act(async () => VoiceEvents.current.dispatchEvent(new MessageEvent(type, {data: JSON.stringify(data)})));
}

describe('VoiceOverlay', () => {
	test('records by shortcut, submits audio, plays the reply and shows the conversation', async () => {
		const resizeWindow = mock(async () => {});
		const view = await mount(<VoiceOverlay />, {platform: fakePlatform({resizeWindow})});
		expect(resizeWindow).toHaveBeenCalledWith('voice-overlay', 520, 93);
		expect(document.body.classList.contains('overlay-window')).toBe(true);
		expect(profiles).toHaveBeenCalledWith('main');
		expect(localStorage.getItem('wingdrive.voice.profileId')).toBe(profile.id);

		await click(view.host.querySelector('.voice-overlay-pill')!);
		await waitForText('Your conversation will appear here.');
		expect(button('Studio voice')).toBeTruthy();
		await shortcut('keydown');
		await waitForText('Listening...');
		expect(start).toHaveBeenCalledTimes(1);
		expect(stop).toHaveBeenCalledTimes(1);
		await shortcut('keyup');
		expect(sendAudio).toHaveBeenCalledWith('main', 'portal:chat:main', recording);
		await waitForText('Processing...');

		await emit('typing_state', {channel_id: 'portal:chat:main', is_typing: true});
		await waitForText('Thinking...');
		await emit('spoken_response', {channel_id: 'other-session', spoken_text: 'Ignore', full_text: 'Ignore'});
		expect(speak).not.toHaveBeenCalled();
		await emit('spoken_response', {
			channel_id: 'portal:chat:main', spoken_text: 'Archive ready', full_text: 'The archive is ready to copy.'
		});
		expect(speak).toHaveBeenCalledWith('Archive ready', 'main', profile.id);
		await waitForText('The archive is ready to copy.');
		await waitForText('Press Option+Shift+Space to talk');
		await click(button('Collapse'));
		expect(view.text()).not.toContain('The archive is ready to copy.');

		view.unmount();
		expect(VoiceEvents.current.close).toHaveBeenCalledTimes(1);
		expect(document.body.classList.contains('overlay-window')).toBe(false);
	}, 15_000);

	test('returns to idle without sending an empty recording', async () => {
		audio = new Blob();
		await mount(<VoiceOverlay />);
		await shortcut('keydown');
		await waitForText('Listening...');
		await shortcut('keyup');
		await waitForText('Press Option+Shift+Space to talk');
		expect(sendAudio).not.toHaveBeenCalled();
	}, 15_000);
});
