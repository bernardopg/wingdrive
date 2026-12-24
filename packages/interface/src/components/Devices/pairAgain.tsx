import {dialogManager, useDialog, type UseDialogProps} from '@wingdrive/primitives';

import {PairingModal} from '../modals/PairingModal';

/** Opens the pairing dialog for a device that is paired on one side only. */
export function pairAgain(name: string): void {
	void dialogManager.create((props: UseDialogProps) => <PairAgain {...props} name={name} />);
}

function PairAgain(props: UseDialogProps & {name: string}) {
	const dialog = useDialog(props);
	return (
		<PairingModal
			isOpen={dialog.state.open}
			peerName={props.name}
			onClose={() => {
				dialogManager.setState(props.id, {open: false});
				dialogManager.remove(props.id);
			}}
		/>
	);
}
