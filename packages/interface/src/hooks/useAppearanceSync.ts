import {useEffect} from 'react';
import {usePlatform} from '../contexts/PlatformContext';
import {useCoreMutation, useCoreQuery} from '../contexts/WingDriveContext';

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
				const {theme, language} = result.data.preferences;
				const {profile} = await appearanceSync('tick', {theme, language});
				if (!profile || stopped) return;
				// A user edit during a slow shared-folder read wins over this snapshot.
				const latest = (await refetch({throwOnError: true})).data?.preferences;
				if (latest?.theme !== theme || latest.language !== language || stopped) return;
				if ((await appearanceSync('status')).status !== 'pending' || stopped) return;
				const saved = await mutateAsync({theme: profile.theme, language: profile.language});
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
