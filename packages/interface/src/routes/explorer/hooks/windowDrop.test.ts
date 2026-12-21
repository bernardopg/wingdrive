import {expect, test} from 'bun:test';
import {useModifierKeysStore} from '../../../hooks/useModifierKeys';
import {canCommit, findDrop, finishDrop, offerDrop} from './windowDrop';

test('a drag can be claimed once and only while both libraries still match', async () => {
	let library = 'A';
	useModifierKeysStore.setState({shift: true});
	const close = offerDrop(
		['/src'],
		() => library,
		() => {}
	);
	try {
		expect(await findDrop(['/other'])).toBeNull();
		const offer = await findDrop(['/src']);
		expect(offer?.operation).toBe('move');
		expect(await canCommit(offer!, 'B')).toBe(false);
		expect(await canCommit(offer!, 'A')).toBe(true);
		expect(await findDrop(['/src'])).toBeNull();
		library = 'B';
		expect(await canCommit(offer!, 'A')).toBe(false);
		close?.();
		expect(await canCommit(offer!, 'A')).toBe(false);
	} finally {
		close?.();
		useModifierKeysStore.setState({shift: false});
	}
});
test('copy refreshes its source only once', async () => {
	let count = 0;
	const close = offerDrop(
		['/src'],
		() => 'A',
		() => count++
	);
	try {
		const offer = await findDrop(['/src']);
		expect(offer?.operation).toBe('copy');
		finishDrop(offer!.id);
		finishDrop(offer!.id);
		await new Promise((resolve) => setTimeout(resolve, 30));
		expect(count).toBe(1);
	} finally {
		close?.();
	}
});
