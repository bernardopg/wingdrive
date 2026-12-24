import {useEffect} from 'react';
import {usePlatform} from '../contexts/PlatformContext';
import {useCoreMutation, useCoreQuery} from '../contexts/WingDriveContext';
import {findCustom} from '../theme/apply';

// Only the primary Explorer owns the loop, even with several windows open.
export function useAppearanceSync() {
	const {appearanceSync, getCurrentWindowLabel} = usePlatform();
	const {refetch} = useCoreQuery({type: 'config.app.get', input: null}, {enabled: false});
	const {mutateAsync} = useCoreMutation('config.app.update');

	useEffect(() => {
		if (!appearanceSync || getCurrentWindowLabel?.() !== 'main') return;
		let stopped = false;
		let timer: ReturnType<typeof setTimeout>;
		async function run() {
			try {
				if (!appearanceSync || (await appearanceSync('status')).status === 'off' || stopped) return;
				const result = await refetch({throwOnError: true});
				if (stopped || !result.data) return;
				const {theme, language, custom_themes} = result.data.preferences;
				// Other devices do not have a custom theme, so they get the built-in one it starts from.
				const shared = findCustom(theme, custom_themes)?.base ?? theme;
				const {profile} = await appearanceSync('tick', {theme: shared, language});
				if (!profile || stopped) return;
				// A user edit during a slow shared-folder read wins over this snapshot.
				const latest = (await refetch({throwOnError: true})).data?.preferences;
				if (latest?.theme !== theme || latest.language !== language || stopped) return;
				if ((await appearanceSync('status')).status !== 'pending' || stopped) return;
				// The other device changed only the language, so the custom theme stays.
				const nextTheme = profile.theme === shared ? theme : profile.theme;
				const saved = await mutateAsync({theme: nextTheme, language: profile.language});
				if (saved.success && !stopped) await refetch();
			} catch {
				// An unavailable folder or daemon is retried with the last confirmed base.
			} finally {
				if (!stopped) timer = setTimeout(run, 10000);
			}
		}
		void run();
		return () => {
			stopped = true;
			clearTimeout(timer);
		};
	}, [appearanceSync, getCurrentWindowLabel, refetch, mutateAsync]);
}
