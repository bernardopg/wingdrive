/**
 * Mounts explorer components inside the provider tree the shell builds: tabs with
 * their router, the top bar, selection, the explorer context, context menus, jobs
 * and drag and drop. Everything is the production code; only the daemon client is the fake from
 * `harness.tsx`.
 */
import type {File, WingPath} from '@wingdrive/ts-client';
import type {ReactElement, ReactNode} from 'react';
import {act, mount, settle, type MountOptions, type Mounted} from './harness';

const {Dialogs, Toaster, TooltipProvider} = await import('@wingdrive/primitives');
const {DndProvider} = await import('../components/DndProvider');
const {JobsProvider} = await import('../components/JobManager/hooks/JobsContext');
const {TabManagerProvider} = await import('../components/TabManager/TabManagerContext');
const {TabView} = await import('../components/TabManager/TabView');
const {WebContextMenuProvider} = await import('../contexts/WebContextMenuContext');
const {ExplorerProvider, useExplorer} = await import('../routes/explorer/context');
const {targetToUrl} = await import('../routes/explorer/context');
const {FileContextMenuProvider} = await import('../routes/explorer/FileContextMenuProvider');
const {OpenFileProvider} = await import('../routes/explorer/OpenFileProvider');
const {SelectionProvider, useSelection} = await import('../routes/explorer/SelectionContext');
const {TopBar, TopBarProvider} = await import('../TopBar');

export const laptopPath = (path: string): WingPath => ({Physical: {device_slug: 'laptop', path}});

export interface ExplorerHandles {
	explorer: ReturnType<typeof useExplorer>;
	selection: ReturnType<typeof useSelection>;
}

export interface ExplorerMountOptions extends MountOptions {
	/** Folder the tab opens in. Defaults to `/home/user/Documents` on `laptop`. */
	path?: WingPath | null;
	/** Files the view publishes as the folder's content. */
	files?: File[];
	/** Files selected before the test starts. */
	selected?: File[];
}

export interface MountedExplorer extends Mounted {
	/** The live explorer and selection contexts, read at call time. */
	handles(): ExplorerHandles;
	/** Run a state change through `act` and wait for the result. */
	run(change: (handles: ExplorerHandles) => unknown): Promise<void>;
}

/**
 * Mount `element` as the content of an explorer tab.
 *
 * The tab starts at `options.path`. `options.files` are published as the folder's
 * content, the way a view does after its listing arrives.
 */
export async function mountExplorer(element: ReactElement, options: ExplorerMountOptions = {}): Promise<MountedExplorer> {
	const path = options.path === undefined ? laptopPath('/home/user/Documents') : options.path;
	localStorage.clear();
	window.history.replaceState(null, '', path ? targetToUrl({type: 'path', path}) : '/explorer');

	let handles: ExplorerHandles | undefined;
	function Probe({children}: {children: ReactNode}) {
		handles = {explorer: useExplorer(), selection: useSelection()};
		return <>{children}</>;
	}
	const routes = [
		{
			path: '*',
			element: (
				<JobsProvider>
					<TopBarProvider>
						<SelectionProvider>
							<ExplorerProvider>
								<WebContextMenuProvider>
									<FileContextMenuProvider>
										<OpenFileProvider>
											<TopBar />
											<Probe>{element}</Probe>
										</OpenFileProvider>
									</FileContextMenuProvider>
								</WebContextMenuProvider>
							</ExplorerProvider>
						</SelectionProvider>
					</TopBarProvider>
				</JobsProvider>
			)
		}
	];

	const view = await mount(
		<TooltipProvider>
			<TabManagerProvider routes={routes}>
				<DndProvider>
					<TabView />
				</DndProvider>
			</TabManagerProvider>
			<Dialogs />
			<Toaster />
		</TooltipProvider>,
		options
	);

	const read = () => {
		if (!handles) throw new Error('the explorer providers did not mount');
		return handles;
	};
	const run = async (change: (handles: ExplorerHandles) => unknown) => {
		await act(async () => {
			await change(read());
		});
		await settle(2);
	};

	if (options.files) await run(({explorer}) => explorer.setCurrentFiles(options.files!));
	if (options.selected) await run(({selection}) => selection.setSelectedFiles(options.selected!));

	return {...view, handles: read, run};
}
