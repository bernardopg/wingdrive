import { getCurrentWindow } from '@tauri-apps/api/window';
import { Wingdrop } from '@wingdrive/interface';

export function WingdropWindow() {
	return (
		<div className="h-screen w-screen bg-sidebar">
			<Wingdrop onClose={() => void getCurrentWindow().close()} />
		</div>
	);
}
