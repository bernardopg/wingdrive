import {useEffect} from 'react';
import {usePlatform} from '../contexts/PlatformContext';
import {useCoreMutation, useCoreQuery} from '../contexts/WingDriveContext';
import {sameAppearance, takeAppearance, toAppearance} from '../theme/portable';

// Only the primary Explorer owns the loop, even with several windows open.
export function useAppearanceSync() {
	const {appearanceSync, getCurrentWindowLabel} = usePlatform();
	const {refetch} = useCoreQuery({type: 'config.app.get', input: null}, {enabled: false});
	const {mutateAsync: update} = useCoreMutation('config.app.update');
	const {mutateAsync: saveTheme} = useCoreMutation('config.themes.save');

	useEffect(() => {
		if (!appearanceSync || getCurrentWindowLabel?.() !== 'main') return;
		let stopped = false;
		let timer: ReturnType<typeof setTimeout>;
		async function run() {
			try {
				if (!appearanceSync || (await appearanceSync('status')).status === 'off' || stopped) return;
				const result = await refetch({throwOnError: true});
				if (stopped || !result.data) return;
				const local = toAppearance(result.data.preferences);
				const {profile} = await appearanceSync('tick', local);
				if (!profile || stopped) return;
				// A user edit during a slow shared-folder read wins over this snapshot.
				const latest = (await refetch({throwOnError: true})).data?.preferences;
				if (!latest || !sameAppearance(toAppearance(latest), local) || stopped) return;
				if ((await appearanceSync('status')).status !== 'pending' || stopped) return;
				if (await takeAppearance(profile, local, saveTheme, update) && !stopped) await refetch();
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
	}, [appearanceSync, getCurrentWindowLabel, refetch, update, saveTheme]);
}
