<script lang="ts">
	import { writeText } from '@tauri-apps/plugin-clipboard-manager';
	import { pushInfoToast } from '$lib/toast';
	import type { Manifest, Plan, Entry } from '$lib/api/lan';
	import { tr, modCount, info, uid, bytes, version, readable } from './ui';
	import Glyph from './Glyph.svelte';
	import Modal from './Modal.svelte';

	let {
		profile,
		prior,
		plan,
		mine,
		host,
		collapse,
		edit,
		pull,
		install,
		remove,
		unavailable,
		installed,
		busy,
		inspect
	}: {
		profile: Manifest;
		prior?: Manifest;
		plan: Plan | null;
		mine: boolean;
		host: string;
		collapse: () => void;
		edit: () => void;
		pull: () => void;
		install: (m: Manifest) => void;
		remove: (m: Manifest) => void;
		unavailable: boolean;
		installed?: string;
		busy: boolean;
		inspect: (version: number) => void;
	} = $props();

	const changes = $derived(!!plan && !!prior && profile.revision !== prior.revision);
	const local = $derived(mine ? profile : prior);
	let all = $state(false);
	let configs = $state(false);
	const configRows = $derived.by(() => {
		const before = new Map(prior?.configs?.map((f) => [f.path, f]));
		const rows = (profile.configs ?? []).map((file) => {
			const old = before.get(file.path);
			before.delete(file.path);
			const status = !changes ? '' : !old ? 'added' : old.sha256 !== file.sha256 ? 'updated' : '';
			return { file, status };
		});
		if (changes) for (const file of before.values()) rows.push({ file, status: 'removed' });
		return rows;
	});
	const configDelta = $derived(configRows.filter((row) => row.status));
	const configList = $derived(
		configs
			? configRows.filter(
					(row) =>
						row.status !== 'removed' &&
						row.file.path.toLowerCase().includes(filter.trim().toLowerCase())
				)
			: changes && !all
				? configDelta
				: []
	);
	let showId = $state(false);
	let filter = $state('');
	let selectVersion = $state(1);
	const added = $derived(new Set(plan?.added));
	const removed = $derived(new Set(plan?.removed));
	const toggled = $derived(new Set(plan?.toggled));
	const updated = $derived(new Set(plan?.updated));
	const localCount = $derived(profile.mods.filter((m) => m.source === 'LAN').length);
	const previous = $derived(new Map(prior?.mods.map((m) => [uid(m), m])));
	const delta = $derived([
		...profile.mods.filter((m) => added.has(uid(m)) || toggled.has(uid(m)) || updated.has(uid(m))),
		...(prior?.mods.filter((m) => removed.has(uid(m))) ?? [])
	]);
	const entries = $derived(changes && !all ? delta : profile.mods);
	const visible = $derived(
		entries.filter((e) => info(e).name.toLowerCase().includes(filter.trim().toLowerCase()))
	);
	const cached = $derived(
		prior?.revision === profile.revision && !plan?.downloads.length && !plan?.configDownloads.length
	);
	const toggleText = (m: Entry) =>
		m.enabled ? tr('Включён', 'Enabled') : tr('Выключен', 'Disabled');
	async function copy(value: string) {
		try {
			await writeText(value);
			pushInfoToast({ message: tr('UUID скопирован', 'UUID copied') });
		} catch (e) {
			pushInfoToast({ message: readable(e) });
		}
	}
</script>

<div class="ln-frame ln-expanded">
	<button
		class="ln-pack ln-row"
		type="button"
		disabled={busy}
		aria-expanded="true"
		onclick={collapse}
	>
		<span class="ln-avatar"><Glyph name="box" size={25} /></span>
		<div class="ln-grow">
			<strong class="ln-title">{profile.name}</strong>
			<span class="ln-short-id">{profile.profileUuid.slice(0, 8)}</span>
			<small
				>{modCount(profile.mods.length)} · {profile.mods.length - localCount} Thunderstore · {localCount}
				LAN</small
			>
		</div>
		<span class="ln-version" class:new={changes}>
			{#if changes && prior}{tr('Версия', 'Version')}
				{prior.revision}
				<Glyph name="arrow" size={15} />
				{profile.revision}
			{:else}{version(profile.revision)}{/if}
		</span>
		<Glyph name="up" />
	</button>
	<div class="ln-tabs">
		{#if changes}<button
				type="button"
				class:chosen={!all && !configs}
				onclick={() => {
					all = false;
					configs = false;
					filter = '';
				}}>{tr('Изменения', 'Changes')} ({delta.length + configDelta.length})</button
			>{/if}
		<button
			type="button"
			class:chosen={(!changes || all) && !configs}
			onclick={() => {
				all = true;
				configs = false;
				filter = '';
			}}>{tr('Все моды', 'All mods')} ({profile.mods.length})</button
		>
		{#if profile.configs?.length}
			<button
				type="button"
				class:chosen={configs}
				onclick={() => {
					configs = true;
					filter = '';
				}}>{tr('Конфиги', 'Configs')} ({profile.configs.length})</button
			>
		{/if}
		<button
			type="button"
			class="ln-row ln-small"
			style="margin-left:auto"
			onclick={() => {
				showId = true;
				selectVersion = profile.revision;
			}}><Glyph name="info" size={16} /> UUID</button
		>
	</div>
	{#if changes && (plan?.nameChanged || plan?.orderChanged)}
		<div class="ln-tip ln-inset">
			{[
				plan.nameChanged ? tr('Изменилось имя', 'Name changed') : '',
				plan.orderChanged ? tr('Изменился порядок модов', 'Order changed') : ''
			]
				.filter(Boolean)
				.join(' · ')}
		</div>
	{/if}
	{#if configs ? configRows.length > 9 : entries.length > 9}
		<div class="ln-inset">
			<input
				bind:value={filter}
				placeholder={tr('Поиск в сборке…', 'Find in profile…')}
				aria-label={tr('Поиск в сборке', 'Find in profile')}
			/>
		</div>
	{/if}
	<div class="ln-modlist">
		{#if !configs}
			{#each visible as m (uid(m))}
				{@const mod = info(m)}
				{@const before = previous.get(uid(m))}
				<div class="ln-mod">
					<span class="ln-mini-icon" class:ln-lan={m.source === 'LAN'}
						><Glyph name={m.source === 'LAN' ? 'network' : 'box'} size={17} /></span
					>
					<span class="ln-grow" class:ln-off={!m.enabled || removed.has(uid(m))}
						>{mod.name}
						{#if m.source === 'LAN'}<small
								>{bytes(m.package.fileSize)} · {m.package.sha256.slice(0, 8)}</small
							>
						{:else}<small>{mod.author}</small>{/if}
					</span>
					<span class="ln-source" class:ln-lan={m.source === 'LAN'}>{m.source}</span>
					<span class="ln-modversion">
						{#if changes && !all && removed.has(uid(m))}<span class="ln-danger"
								>{tr('Удалён', 'Removed')}</span
							>
						{:else}
							{#if changes && updated.has(uid(m)) && before}
								{@const prev = info(before)}
								{#if prev.version === mod.version}<small
										>{tr('Новая сборка ZIP', 'Rebuilt ZIP')}</small
									>
								{:else}<span class="ln-muted">{prev.version} → </span>{/if}
							{/if}
							{mod.version}
							{#if changes && added.has(uid(m))}<small class="ln-highlight"
									>+ {tr('Добавлен', 'Added')}</small
								>{/if}
							{#if !m.enabled || (changes && toggled.has(uid(m)))}<small>{toggleText(m)}</small
								>{/if}
						{/if}
					</span>
				</div>
			{:else}{#if !configList.length}<div class="ln-inset ln-muted">
						{tr('Нет модов для отображения', 'No mods to display')}
					</div>{/if}{/each}
		{/if}
		{#each configList as row (row.file.path)}
			<div class="ln-mod">
				<span class="ln-mini-icon"><Glyph name="file" size={17} /></span>
				<span class="ln-grow ln-word" class:ln-off={row.status === 'removed'}>
					{row.file.path}
					{#if row.status}
						<small
							class:ln-danger={row.status === 'removed'}
							class:ln-highlight={row.status !== 'removed'}
						>
							{row.status === 'removed'
								? tr('Конфиг убран', 'Config removed')
								: row.status === 'updated'
									? tr('Конфиг изменён', 'Config changed')
									: tr('Конфиг добавлен', 'Config added')}
						</small>
					{/if}
				</span>
				<span class="ln-small ln-muted">{bytes(row.file.fileSize)}</span>
			</div>
		{:else}
			{#if configs}<div class="ln-inset ln-muted">
					{tr('Файлы не найдены.', 'No matching files.')}
				</div>{/if}
		{/each}
	</div>
	{#if unavailable && prior}
		<p class="ln-tip ln-inset">
			{tr(
				'У владельца сборка недоступна. Сохранённая версия осталась на этом ПК.',
				'The publication is unavailable. You can still use the version saved on this computer.'
			)}
		</p>
	{/if}
	{#if !mine && plan && !cached}
		<div class="ln-bottom ln-row ln-between ln-wrap">
			<span class="ln-secondary ln-small"
				>{[
					bytes(plan.downloadBytes) + ' ' + tr('по LAN', 'over LAN'),
					plan.downloads.length ? plan.downloads.length + ' ZIP' : '',
					plan.configDownloads.length
						? tr('Конфиги', 'Configs') + ' ' + plan.configDownloads.length
						: ''
				]
					.filter(Boolean)
					.join(' · ')}</span
			>
			<button type="button" class="ln-btn primary" disabled={busy} onclick={pull}
				><Glyph name="download" />{changes
					? tr('Скачать обновление', 'Download update')
					: tr('Скачать сборку', 'Download profile')}</button
			>
		</div>
	{/if}
	{#if local}
		<div class="ln-bottom ln-space">
			{#if !mine || installed}
				<div class="ln-row ln-wrap ln-small">
					{#if !mine}
						<span class="ln-row ln-highlight"
							><Glyph name="check" size={16} />{tr('В подписках', 'Subscribed')} · {version(
								local.revision
							)}</span
						>
					{/if}
					{#if installed}<span class="ln-muted ln-word"
							>{tr('Профиль', 'Profile')} · {installed}</span
						>{/if}
				</div>
			{/if}
			<div class="ln-row ln-wrap ln-profile-actions">
				<button
					type="button"
					class="ln-link ln-remove"
					disabled={busy}
					onclick={() => remove(local)}
				>
					<Glyph name={mine ? 'trash' : 'subscribed'} size={16} />{mine
						? tr('Удалить сборку', 'Delete publication')
						: tr('Отписаться', 'Unsubscribe')}
				</button>
				{#if mine}
					<button type="button" class="ln-btn small" disabled={busy} onclick={edit}>
						<Glyph name="edit" size={16} />{tr('Изменить сборку', 'Edit profile')}
					</button>
				{/if}
				<button
					type="button"
					class="ln-btn primary small"
					disabled={busy || (!mine && !!plan && !cached && !changes)}
					onclick={() => install(local)}
				>
					<Glyph name="box" size={16} />{tr(
						'Собрать профиль из сборки',
						'Create profile from collection'
					)}
				</button>
			</div>
		</div>
	{/if}
</div>

{#if showId}
	<Modal title={tr('Идентификаторы сборки', 'Profile identifiers')} close={() => (showId = false)}>
		<strong>{profile.name} · {version(profile.revision)}</strong>
		{#each [[tr('UUID сборки', 'Profile UUID'), profile.profileUuid], [tr('Репозиторий', 'Repository') + ' · ' + host, profile.repositoryUuid]] as pair}
			<div class="ln-field">
				{pair[0]}
				<div class="ln-row">
					<code class="ln-code ln-grow">{pair[1]}</code>
					<button
						type="button"
						class="ln-icon"
						title={tr('Копировать', 'Copy')}
						aria-label={tr('Копировать', 'Copy') + ' ' + pair[0]}
						onclick={() => copy(pair[1])}><Glyph name="copy" /></button
					>
				</div>
			</div>
		{/each}
		{#if mine && profile.revision > 1}
			<form
				class="ln-row ln-endfield"
				onsubmit={(e) => {
					e.preventDefault();
					showId = false;
					inspect(selectVersion);
				}}
			>
				<label class="ln-field ln-grow"
					>{tr('Предыдущая версия', 'Previous version')}<input
						type="number"
						min="1"
						max={profile.revision}
						required
						bind:value={selectVersion}
					/></label
				>
				<button class="ln-btn" type="submit">{tr('Открыть', 'Open')}</button>
			</form>
		{/if}
		<div class="ln-end">
			<button class="ln-btn" type="button" onclick={() => (showId = false)}
				>{tr('Готово', 'Done')}</button
			>
		</div>
	</Modal>
{/if}
