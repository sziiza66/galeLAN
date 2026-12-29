<script lang="ts">
	import { onMount } from 'svelte';
	import * as net from '$lib/api/lan';
	import profiles from '$lib/state/profile.svelte';
	import { tr, parts, readable, modCount, toSelection, version } from './ui';
	import { network } from './session.svelte';
	import { publishArchives, builds } from './catalog';
	import Modal from './Modal.svelte';
	import ConfigPicker from './ConfigPicker.svelte';
	import DependencyNotice from './DependencyNotice.svelte';
	import Glyph from './Glyph.svelte';

	let {
		game,
		editing = null,
		close,
		done
	}: {
		game: string;
		editing?: net.Manifest | null;
		close: () => void;
		done: (manifest: net.Manifest) => void;
	} = $props();

	let all = $state.raw<net.Package[]>([]);
	const byVersion = $derived(new Map(all.map((p) => [p.versionUuid, p])));
	let pins = $state<Record<string, string>>({});
	let stock = $state.raw<[string, number][] | null>(null);
	let source = $state('current');
	let draft = $state<net.Draft | null>(null);
	let configSource = $state.raw<net.ConfigSource | null>(null);
	let configs = $state.raw<net.ConfigSelection | null>(null);
	let add = $state('');
	let filter = $state('');
	let busy = $state(false);
	let error = $state('');
	const duplicates = $derived(builds(all));
	const available = $derived(profiles.list.filter((p) => !p.missing));
	const active = $derived(profiles.active);
	const userSelected = $derived(
		source === 'current' ? active : available.find((p) => source === 'p' + p.id)
	);
	const names = $derived(
		draft?.mods.map((item) =>
			item.source === 'LAN'
				? (byVersion.get(item.versionUuid)?.name ?? item.versionUuid)
				: parts(item).name
		) ?? []
	);
	const units = $derived(draft?.mods.filter((item) => item.source === 'LAN').length ?? 0);
	const canSubmit = $derived(
		!!draft &&
			!!draft.name.trim() &&
			draft.mods.length > 0 &&
			draft.mods.every((item) => item.source === 'Thunderstore' || byVersion.has(item.versionUuid))
	);
	const selectedBuilds = $derived(
		draft?.mods.filter((item) => item.source === 'LAN').map((item) => item.versionUuid) ?? []
	);

	async function task(fn: () => Promise<void>) {
		if (busy) return;
		busy = true;
		error = '';
		try {
			await fn();
		} catch (e) {
			error = readable(e);
		} finally {
			busy = false;
		}
	}

	async function refresh() {
		all = (await net.catalog()).packages.filter((p) => p.game === game);
	}

	function original() {
		configs = null;
		configSource = null;
		if (editing)
			draft = { name: editing.name, game: editing.game, mods: editing.mods.map(toSelection) };
	}

	onMount(() => {
		original();
		void task(refresh);
	});

	async function listStock() {
		await task(async () => {
			stock = await net.stockProfiles(game);
			if (stock.length) source = 's0';
			else
				error = tr(
					'В обычном Gale нет доступных профилей этой игры.',
					'No stock Gale profiles for this game.'
				);
		});
	}
	function zip() {
		void task(async () => {
			try {
				await publishArchives(game);
			} finally {
				await refresh();
			}
		});
	}
	function load() {
		void task(async () => {
			configs = null;
			configSource = null;
			if (source === 'empty') {
				draft = { game, name: editing?.name || active?.name || '', mods: [] };
			} else {
				const chosen = source.startsWith('s') ? stock?.[Number(source.slice(1))]?.[0] : null;
				const applicable = Object.fromEntries(Object.entries(pins).filter(([, id]) => id));
				if (!chosen && !userSelected) throw Error(tr('Выберите профиль.', 'Select a profile.'));
				const profileId = userSelected?.id;
				configSource = chosen
					? { type: 'stock', name: chosen }
					: { type: 'local', profileId: profileId! };
				const value = chosen
					? await net.stockDraft(game, chosen, applicable)
					: await net.draft(profileId!, applicable);
				if (value.game !== game)
					throw Error(tr('Активная игра изменилась.', 'Active game changed.'));
				draft = { ...value, name: editing?.name ?? value.name };
			}
			filter = '';
		});
	}
	function addSelected() {
		if (!draft || !add) return;
		const item = byVersion.get(add);
		if (!item) return;
		const idx = draft.mods.findIndex(
			(m) => m.source === 'LAN' && byVersion.get(m.versionUuid)?.packageUuid === item.packageUuid
		);
		const selection: net.Selection = {
			source: 'LAN',
			versionUuid: add,
			enabled: idx < 0 || draft.mods[idx].enabled
		};
		if (idx < 0) draft.mods.push(selection);
		else draft.mods[idx] = selection;
		add = '';
		filter = '';
	}
	function applyDependency(item: net.PublicMod) {
		if (!draft || busy) return;
		const present = draft.mods.find(
			(m) => m.source === 'Thunderstore' && m.packageUuid === item.packageUuid
		);
		if (present) present.enabled = true;
		else draft.mods.unshift(item);
		filter = '';
	}

	function submit() {
		void task(async () => {
			if (!draft || !canSubmit) return;
			const update = editing
				? { profileUuid: editing.profileUuid, expectedRevision: editing.revision }
				: null;
			const saved = await net.publishProfile(
				{ ...$state.snapshot(draft), name: draft.name.trim() },
				update,
				configs
			);
			done(saved);
		});
	}
</script>

<Modal
	title={editing
		? tr('Обновить сборку', 'Update profile')
		: tr('Опубликовать сборку', 'Publish a profile')}
	{close}
	{busy}
	wide
>
	{#if editing}<p class="ln-tip ln-word">
			{editing.name} · {version(editing.revision)} · {editing.profileUuid}
		</p>{/if}
	{#if !draft}
		<div class="ln-frame ln-space">
			<label class="ln-field"
				>{tr('Источник сборки', 'Profile source')}
				<select bind:value={source} disabled={busy}>
					{#if active && !active.missing}<option value="current"
							>{tr('Текущий профиль', 'Current profile')} · {active.name} ({active.modCount})</option
						>{/if}
					{#each available.filter((p) => p.id !== active?.id) as p}<option value={'p' + p.id}
							>{p.name} ({p.modCount})</option
						>{/each}
					{#each stock ?? [] as row, i}<option value={'s' + i}>Gale · {row[0]} ({row[1]})</option
						>{/each}
					<option value="empty"
						>{tr('Пустой черновик для локальных ZIP', 'Empty draft for local ZIPs')}</option
					>
				</select>
			</label>
			<div class="ln-row ln-wrap ln-between">
				<button class="ln-link" disabled={busy} type="button" onclick={listStock}
					><Glyph name="storage" size={16} />{tr(
						'Найти профили обычного Gale',
						'Find stock Gale profiles'
					)}</button
				>
				<span class="ln-muted ln-small">{tr('Только чтение', 'Read only')}</span>
			</div>
		</div>
		<div class="ln-row ln-wrap">
			<button class="ln-btn" disabled={busy} type="button" onclick={zip}
				><Glyph name="plus" />{tr('Добавить ZIP в каталог', 'Add ZIPs to catalog')}</button
			>
			<span class="ln-muted">{tr('Архивы в каталоге', 'ZIPs in catalog')} · {all.length}</span>
		</div>
		<p class="ln-tip">
			{tr(
				'Для каждого локального мода, включая выключенные, нужен исходный ZIP в каталоге. В сборку попадут версии и переключатели. Конфиги можно выбрать на следующем шаге.',
				'Register original ZIPs, including disabled mods. The draft includes versions and enabled states. You can select config files in the next step.'
			)}
		</p>
		{#each duplicates as [label, variants]}
			<label class="ln-field"
				>{label} · {tr(
					'Выберите выпуск при совпадении версий',
					'Choose a build for duplicate versions'
				)}
				<select bind:value={pins[variants[0].name]}>
					<option value="">{tr('Без привязки', 'No pin')}</option>
					{#each variants as p}<option value={p.versionUuid}
							>{p.version} · {p.sha256.slice(0, 14)}</option
						>{/each}
				</select>
			</label>
		{/each}
	{:else}
		<label class="ln-field"
			>{tr('Название сборки', 'Profile name')}<input
				maxlength="90"
				bind:value={draft.name}
				disabled={busy}
			/></label
		>
		<div class="ln-row ln-wrap ln-between">
			<strong
				>{modCount(draft.mods.length)} · {units} LAN · {draft.mods.length - units} Thunderstore</strong
			>
			<button
				type="button"
				class="ln-link"
				disabled={busy}
				onclick={() => {
					draft = null;
					error = '';
				}}>{tr('Выбрать другой источник', 'Change source')}</button
			>
		</div>
		<ConfigPicker
			{game}
			previous={editing?.configs ?? []}
			suggested={configSource}
			bind:selection={configs}
			{busy}
		/>
		<div class="ln-row">
			<select
				class="ln-grow"
				bind:value={add}
				aria-label={tr('Добавить или сменить версию', 'Add mod or change release')}
				disabled={busy}
			>
				<option value=""
					>{tr('Добавить или сменить версию мода', 'Add mod or change release')}</option
				>
				{#each all as p}
					<option value={p.versionUuid} disabled={selectedBuilds.includes(p.versionUuid)}
						>{p.name} {p.version} · {p.sha256.slice(0, 8)}</option
					>
				{/each}
			</select>
			<button
				class="ln-icon"
				type="button"
				disabled={!add || busy}
				title={tr('Применить', 'Apply')}
				aria-label={tr('Применить', 'Apply')}
				onclick={addSelected}><Glyph name="plus" /></button
			>
			<button class="ln-btn small" type="button" disabled={busy} onclick={zip}
				>{tr('Добавить ZIP', 'Add ZIP')}</button
			>
		</div>
		{#if draft.mods.length > 8}<input
				bind:value={filter}
				placeholder={tr('Найти в составе…', 'Find in profile…')}
				aria-label={tr('Найти в составе', 'Find in profile')}
			/>{/if}
		<DependencyNotice input={draft} apply={applyDependency} {busy} />
		<div class="ln-review-list">
			{#each draft.mods as item, i (item.versionUuid)}
				{#if names[i].toLowerCase().includes(filter.toLowerCase())}
					<div class="ln-mod">
						<span class="ln-grow ln-word" class:ln-off={!item.enabled}>{names[i]}</span>
						<span class="ln-source" class:ln-lan={item.source === 'LAN'}>{item.source}</span>
						<span class="ln-small ln-muted"
							>{item.source === 'LAN'
								? byVersion.get(item.versionUuid)?.version
								: parts(item).version}</span
						>
						<button
							type="button"
							class="ln-switch"
							disabled={busy}
							role="switch"
							aria-checked={item.enabled}
							aria-label={names[i]}
							onclick={() => (item.enabled = !item.enabled)}><span></span></button
						>
						<button
							type="button"
							class="ln-icon"
							disabled={busy}
							aria-label={tr('Убрать из сборки ', 'Remove from draft ') + names[i]}
							onclick={() => draft?.mods.splice(i, 1)}><Glyph name="close" size={16} /></button
						>
					</div>
				{/if}
			{/each}
			{#if !draft.mods.length}<p class="ln-tip">
					{tr('Добавьте моды из каталога выше.', 'Add mods from the catalog above.')}
				</p>{/if}
		</div>
		<p class="ln-tip">
			{tr(
				'Переключатели меняют только черновик. Публикация сохраняет его в вашем каталоге.',
				'The switches affect this draft only. Publishing saves it to your catalog.'
			)}
		</p>
	{/if}
	{#if network.active?.visible}
		<div class="ln-caution">
			{tr(
				'Опубликованные сборки и ZIP будут сразу видны группе',
				'Published profiles and ZIPs will be visible immediately to'
			)} «{network.active.name}».
		</div>
	{/if}
	{#if error}<div class="ln-error" role="alert">{error}</div>{/if}
	<div class="ln-end">
		{#if !draft && editing}<button type="button" disabled={busy} class="ln-link" onclick={original}
				>{tr('Вернуться к версии', 'Return to version')} {editing.revision}</button
			>{/if}
		<button class="ln-btn" type="button" disabled={busy} onclick={close}
			>{tr('Отмена', 'Cancel')}</button
		>
		{#if draft}
			<button class="ln-btn primary" type="button" disabled={!canSubmit || busy} onclick={submit}
				><Glyph name="upload" />{busy
					? tr('Сохранение…', 'Saving…')
					: editing
						? tr('Сохранить версию', 'Save version')
						: tr('Опубликовать', 'Publish')}</button
			>
		{:else}
			<button class="ln-btn primary" type="button" disabled={busy} onclick={load}
				>{busy ? tr('Чтение…', 'Reading…') : tr('Проверить состав', 'Review mods')}<Glyph
					name="right"
				/></button
			>
		{/if}
	</div>
</Modal>
