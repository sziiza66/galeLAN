import { open } from '@tauri-apps/plugin-dialog';
import * as net from '$lib/api/lan';
import { tr, readable } from './ui';
import { pushInfoToast } from '$lib/toast';

export async function publishArchives(game: string) {
	const paths = await open({
		directory: false,
		multiple: true,
		filters: [{ name: 'ZIP', extensions: ['zip'] }],
		title: tr('Добавить ZIP в мой репозиторий', 'Add ZIPs to my repository')
	});
	if (!paths?.length) return;
	const names: string[] = [];
	const failures: string[] = [];
	for (const path of paths) {
		try {
			const p = await net.publishZip(game, path);
			names.push(p.name);
		} catch (e) {
			failures.push((path.split(/[\\/]/).pop() ?? 'ZIP') + ' · ' + readable(e));
		}
	}
	if (names.length)
		pushInfoToast({ message: tr('В каталоге', 'In repository') + ' · ' + names.join(', ') });
	if (failures.length) throw Error(failures.join('; '));
}

export function builds(pkgs: net.Package[]) {
	const versions = new Map<string, net.Package[]>();
	for (const p of pkgs) {
		const id = p.name + ' ' + p.version;
		versions.set(id, [...(versions.get(id) ?? []), p]);
	}
	return [...versions.entries()].filter(([, items]) => items.length > 1);
}
