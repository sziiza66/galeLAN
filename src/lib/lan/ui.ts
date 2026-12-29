import { getLocale } from '$lib/paraglide/runtime';
import type { Manifest, Entry, Selection, PublicMod } from '$lib/api/lan';

export const tr = (ru: string, en: string) => (getLocale().startsWith('ru') ? ru : en);

export function bytes(n: number) {
	if (!n) return tr('0 Б', '0 B');
	const scale = n < 1024 ? 0 : n < 1024 * 1024 ? 1 : n < 1024 * 1024 * 1024 ? 2 : 3;
	const units = tr('Б КиБ МиБ ГиБ', 'B KiB MiB GiB').split(' ');
	return (
		(n / 1024 ** scale).toLocaleString(getLocale(), { maximumFractionDigits: 2 }) +
		' ' +
		units[scale]
	);
}

export function modCount(count: number) {
	const ru =
		count % 100 >= 11 && count % 100 <= 14
			? 'модов'
			: count % 10 === 1
				? 'мод'
				: count % 10 >= 2 && count % 10 <= 4
					? 'мода'
					: 'модов';
	return `${count} ${tr(ru, count === 1 ? 'mod' : 'mods')}`;
}

export const uid = (item: Entry) =>
	item.source === 'LAN' ? item.package.packageUuid : item.packageUuid;
export const keyFor = (m: Pick<Manifest, 'repositoryUuid' | 'profileUuid'>) =>
	m.repositoryUuid + '/' + m.profileUuid;
export const version = (n: number) => tr('Версия ', 'Version ') + n;

export function parts(item: PublicMod) {
	const match = /^(.*)-([^-]+)-([0-9]+\.[0-9]+\.[0-9]+(?:[-+].*)?)$/.exec(item.fullName);
	return match
		? { author: match[1], name: match[2], version: match[3] }
		: { author: '', name: item.fullName, version: '' };
}

export const info = (item: Entry) =>
	item.source === 'LAN'
		? { author: 'LAN', name: item.package.name, version: item.package.version }
		: parts(item);
export const toSelection = (item: Entry): Selection =>
	item.source === 'LAN'
		? { source: 'LAN', versionUuid: item.package.versionUuid, enabled: item.enabled }
		: { ...item };

export function readable(error: unknown): string {
	const msg = String(
		error instanceof Error ? error.message : ((error as { message?: string })?.message ?? error)
	);
	const matches: [string, string, string][] = [
		[
			'publication changed or was removed',
			'Сборка изменилась или уже удалена. Обновите список.',
			'The publication changed or has been removed. Refresh the list.'
		],
		[
			'subscription changed or was removed',
			'Подписка изменилась или уже удалена. Обновите список.',
			'The subscription changed or was removed. Refresh the list.'
		],
		[
			'unknown profile or revision',
			'Эта версия сборки больше недоступна. Обновите список.',
			'This profile version is no longer available. Refresh the list.'
		],
		[
			'unsupported profile schema',
			'Формат сборки отличается. Сравните версии Gale LAN и обновите старый клиент.',
			'Incompatible profile format. Compare Gale LAN versions and update the older client.'
		],
		[
			'a LAN profile operation is in progress',
			'Дождитесь завершения операции со сборкой.',
			'Wait for the current profile operation to finish.'
		],
		[
			'refresh the config selection',
			'Настройки изменились. Обновите список конфигов и проверьте выбор.',
			'Settings changed. Refresh the config list and review your selection.'
		],
		[
			'missing or damaged config',
			'Конфиг отсутствует или повреждён. Скачайте сборку ещё раз.',
			'Missing or damaged config. Download the profile again.'
		],
		[
			'configs exceed 32',
			'Общий размер конфигов превышает 32 МиБ. Выберите меньше файлов.',
			'Configs exceed 32 MiB. Select fewer files.'
		],
		['too many config', 'Выберите до 1024 конфигов.', 'Select up to 1,024 config files.'],
		[
			'unsafe config location',
			'Путь к файлу настроек содержит ссылку или недоступен.',
			'A config path contains a link or is unavailable.'
		],
		['conflicting or older', 'Получена устаревшая версия группы.', 'Outdated group version.'],
		[
			'invalid invitation file',
			'Выберите файл приглашения Gale LAN.',
			'Choose a Gale LAN invitation file.'
		],
		[
			'expected a Gale LAN',
			'Выберите приглашение в группу формата Gale LAN 2. Старые сеансовые файлы не подходят.',
			'Choose a Gale LAN 2 group invitation. Old session files cannot be used.'
		],
		['already in group', 'Этот компьютер уже в группе.', 'This computer is already in the group.'],
		[
			'already received',
			'Это приглашение уже есть в списке.',
			'This invitation is already listed.'
		],
		[
			'no longer available',
			'Приглашение уже использовано, отозвано или устарело.',
			'This invitation was used, cancelled or expired.'
		],
		[
			'another network',
			'Адрес приглашения недоступен на этом адаптере. Проверьте сеть и VPN.',
			'Check the network and VPN. This adapter cannot reach the invitation address.'
		],
		[
			'invitation expired',
			'Приглашение истекло. Попросите новое.',
			'This invitation expired. Ask for a new one.'
		],
		[
			'address outside',
			'Укажите IP и порт участника в выбранной сети.',
			'Use an address and port in the selected network.'
		],
		[
			'adapter unavailable',
			'Сетевой адаптер недоступен. Измените подключение в параметрах группы.',
			'Network adapter unavailable. Choose a different one in group settings.'
		],
		[
			'manualOnly',
			'Автопоиск недоступен. Укажите адрес вручную или используйте файл.',
			'Discovery unavailable. Enter an address or use a file.'
		],
		['10048', 'Адрес уже занят. Измените порт группы.', 'Address is busy. Change the group port.'],
		[
			'os error 80',
			'Файл уже существует. Выберите новое имя.',
			'File already exists. Choose a new filename.'
		],
		['os error 183', 'Выберите другое имя файла.', 'Choose a different filename.'],
		[
			'stale revision',
			'Сборка изменилась. Откройте свежую версию.',
			'This profile changed. Open the latest version.'
		],
		[
			'review the new revision',
			'Владелец обновил сборку. Сверьте изменения ещё раз.',
			'The owner published an update. Review it again.'
		],
		['repository is hidden', 'Доступ к репозиторию закрыт.', 'The repository is hidden.'],
		[
			'peer offline',
			'Компьютер отключён или скрыл репозиторий.',
			'The peer is offline or has hidden the repository.'
		],
		[
			'choose a new profile name',
			'Такой профиль уже есть. Укажите другое имя.',
			'Use a different profile name.'
		],
		['invalid local profile name', 'Недопустимое имя профиля.', 'Invalid profile name.'],
		[
			'missing root manifest',
			'В корне ZIP должен быть manifest.json.',
			'The ZIP needs a root manifest.json.'
		],
		[
			'ZIP entry',
			'Проверьте содержимое ZIP и пути к файлам.',
			'Check the ZIP contents and entry paths.'
		],
		[
			'membership changed',
			'Состав группы изменился. Обновите список.',
			'Group membership changed. Refresh the list.'
		]
	];
	const hit = matches.find(([test]) => msg.includes(test));
	if (hit) return tr(hit[1], hit[2]);
	const pkg = msg.match(/original ZIP for (.+?) with the matching/);
	if (pkg)
		return (
			tr(
				'Сначала добавьте исходный ZIP нужной версии для ',
				'Add the matching original ZIP first for '
			) +
			pkg[1] +
			'.'
		);
	const missing = msg.match(/required Thunderstore release unavailable: ([^\s]+)/);
	if (missing)
		return (
			tr(
				'Не найдена версия в каталоге Thunderstore. Дождитесь загрузки каталога и проверьте ',
				'Release unavailable. Wait for Thunderstore and check '
			) + missing[1]
		);
	return msg;
}
