<script lang="ts">
	import * as net from '$lib/api/lan';
	import profiles from '$lib/state/profile.svelte';
	import { tr, bytes, readable } from './ui';
	import Modal from './Modal.svelte';
	import ConfigTree from './ConfigTree.svelte';
	import Glyph from './Glyph.svelte';

	let {
		game,
		previous,
		suggested,
		selection = $bindable(),
		busy
	}: {
		game: string;
		previous: net.ConfigFile[];
		suggested: net.ConfigSource | null;
		selection: net.ConfigSelection | null;
		busy: boolean;
	} = $props();
	let dialog = $state(false);
	let loading = $state(false);
	let stock = $state.raw<[string, number][]>([]);
	let files = $state.raw<net.ConfigChoice[]>([]);
	let source = $state.raw<net.ConfigSource | null>(null);
	let skipped = $state(0);
	let error = $state('');
	let stockError = $state('');
	const retained = $derived(selection?.files ?? previous);
	const enabled = $derived(retained.length > 0);
	const choices = $derived(files.filter((c) => c.included).map((c) => c.file));
	const selectedSize = $derived(choices.reduce((n, f) => n + f.fileSize, 0));
	const tooLarge = $derived(choices.length > 1024 || selectedSize > 32 * 1024 * 1024);
	const available = $derived(profiles.list.filter((p) => !p.missing));
	const current = $derived(
		source?.type === 'local'
			? 'p' + source.profileId
			: source?.type === 'stock'
				? 's' + source.name
				: ''
	);
	const diff = $derived.by(() => {
		const before = new Map(previous.map((item) => [item.path, item.sha256]));
		let added = 0,
			changed = 0;
		for (const file of choices) {
			if (!before.has(file.path)) added++;
			else if (before.get(file.path) !== file.sha256) changed++;
			before.delete(file.path);
		}
		return { added, changed, removed: before.size };
	});

	// null means the first read of a new profile. An empty list is an
	// explicit selection and must stay empty when the user refreshes.
	const initialFiles = $derived(retained.length ? retained : previous.length ? previous : null);

	async function read(
		src: net.ConfigSource | null,
		keep: net.ConfigFile[] | null,
		respectExclusions = false
	) {
		source = src;
		loading = true;
		error = '';
		skipped = 0;
		files = [];
		try {
			if (!src) return;
			const list = await net.configFiles(game, src);
			const checked = keep ? new Set(keep.map((f) => f.path)) : null;
			files = list.files.map((c) => ({
				...c,
				included: checked
					? checked.has(c.file.path) && (!respectExclusions || c.included)
					: c.included
			}));
			skipped = list.skipped;
		} catch (e) {
			error = readable(e);
		} finally {
			loading = false;
		}
	}
	async function open() {
		dialog = true;
		loading = true;
		stockError = '';
		files = [];
		try {
			stock = await net.stockProfiles(game);
		} catch (e) {
			stockError = readable(e);
			stock = [];
		}
		const initial = selection?.source ?? suggested;
		await read(initial, initialFiles, !selection?.source);
	}
	function switchTo(value: string) {
		void read(
			value.startsWith('p')
				? { type: 'local', profileId: Number(value.slice(1)) }
				: value.startsWith('s')
					? { type: 'stock', name: value.slice(1) }
					: null,
			files.length ? choices : initialFiles,
			true
		);
	}
	function save() {
		if (!source || !choices.length || tooLarge || loading) return;
		selection = { source, files: choices };
		dialog = false;
	}
</script>

<div class="ln-frame ln-space ln-config-publish">
	<div class="ln-row ln-wrap ln-between">
		<label class="ln-check ln-grow">
			<input
				type="checkbox"
				checked={enabled}
				disabled={busy}
				onchange={(e) => {
					if (e.currentTarget.checked) {
						e.currentTarget.checked = false;
						void open();
					} else selection = { source: null, files: [] };
				}}
			/>
			<span
				><b>{tr('Включить конфиги', 'Include config files')}</b>
				{#if enabled}<small
						>{retained.length} · {bytes(retained.reduce((n, f) => n + f.fileSize, 0))}{!selection
							? tr(' · из прошлой версии', ' · from the previous version')
							: ''}</small
					>{/if}
			</span>
		</label>
		<button type="button" class="ln-link" disabled={busy} onclick={open}
			>{enabled
				? tr('Изменить выбор', 'Change selection')
				: tr('Выбрать файлы', 'Select files')}<Glyph name="right" size={15} /></button
		>
	</div>
	{#if previous.length && !enabled}
		<p class="ln-tip">
			{tr(
				'Новая версия будет без конфигов. В прошлых версиях они останутся.',
				'The new version will have no configs. Earlier versions retain their copies.'
			)}
		</p>
	{:else if enabled && selection}
		<p class="ln-tip">
			{tr(
				'Выбранные файлы будут доступны группе вместе с этой версией.',
				'Selected files will be available to the group with this version.'
			)}
		</p>
	{/if}
</div>

{#if dialog}
	<Modal
		title={tr('Конфиги сборки', 'Profile config files')}
		wide
		close={() => (dialog = false)}
		busy={loading}
	>
		<div class="ln-row ln-endfield">
			<label class="ln-field ln-grow"
				>{tr('Взять настройки из профиля', 'Read settings from profile')}
				<select
					value={current}
					onchange={(e) => switchTo(e.currentTarget.value)}
					disabled={loading}
				>
					<option value="" disabled>{tr('Выберите профиль', 'Select a profile')}</option>
					{#each available as profile}<option value={'p' + profile.id}
							>Gale LAN · {profile.name}</option
						>{/each}
					{#each stock as pair}<option value={'s' + pair[0]}>Gale · {pair[0]}</option>{/each}
				</select>
			</label>
			<button
				class="ln-btn"
				type="button"
				disabled={!source || loading}
				onclick={() => read(source, files.length ? choices : initialFiles)}
				><Glyph name="refresh" size={16} />{tr('Обновить', 'Refresh')}</button
			>
		</div>
		{#if stockError}<p class="ln-tip">Gale · {stockError}</p>{/if}
		{#if loading}<p class="ln-tip">{tr('Поиск конфигов…', 'Finding configs…')}</p>
		{:else if files.length}
			<ConfigTree items={files} change={(value) => (files = value)} />
			{#if previous.length}
				<p class="ln-small ln-secondary">
					{tr('Добавлено', 'Added')} · {diff.added}
					{tr('Изменено', 'Changed')} · {diff.changed}
					{tr('Убрано', 'Removed')} · {diff.removed}
				</p>
			{/if}
		{:else if error}<div class="ln-error" role="alert">{error}</div>
		{:else if source}<p class="ln-tip">
				{tr(
					'В этом профиле ещё нет доступных конфигов. Проверьте папку после запуска игры.',
					'No configs are available in this profile yet. Check again after launching the game.'
				)}
			</p>
		{:else if previous.length}
			<p class="ln-tip">
				{tr(
					'Выберите профиль, чтобы обновить файлы. До этого сохранится прежний набор.',
					'Choose a profile to refresh the files. The previous selection is retained until then.'
				)}
			</p>
			<div class="ln-review-list">
				{#each previous as file}<div class="ln-row ln-small">
						<span class="ln-grow">{file.path}</span>{bytes(file.fileSize)}
					</div>{/each}
			</div>
		{/if}
		{#if skipped}<p class="ln-tip">
				{tr(
					'Пропущены недоступные файлы и файлы больше 8 МиБ',
					'Skipped unreadable files and files above 8 MiB'
				)} · {skipped}
			</p>{/if}
		{#if tooLarge}<div class="ln-error">
				{tr('Максимум 1024 файла и 32 МиБ на сборку.', 'Up to 1,024 files and 32 MiB per profile.')}
			</div>{/if}
		<p class="ln-caution">
			{tr(
				'Снимите галочки с личных файлов и файлов с паролями или ключами. Опубликованные конфиги сохраняются в истории версий.',
				'Uncheck personal files and files with passwords or keys. Published config files stay available in version history.'
			)}
		</p>
		<div class="ln-end">
			<button type="button" class="ln-btn" disabled={loading} onclick={() => (dialog = false)}
				>{tr('Отмена', 'Cancel')}</button
			>
			<button
				type="button"
				class="ln-btn primary"
				disabled={loading || !choices.length || tooLarge || !source}
				onclick={save}>{tr('Добавить в сборку', 'Include in profile')} ({choices.length})</button
			>
		</div>
	</Modal>
{/if}
