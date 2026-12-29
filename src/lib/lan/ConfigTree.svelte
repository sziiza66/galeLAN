<script lang="ts">
	import FileTree from '$lib/components/ui/FileTree.svelte';
	import type { ConfigChoice } from '$lib/api/lan';
	import { tr, bytes } from './ui';

	let { items, change }: { items: ConfigChoice[]; change: (items: ConfigChoice[]) => void } =
		$props();
	let filter = $state('');
	const query = $derived(filter.trim().toLowerCase());
	const selected = $derived(items.filter((c) => c.included));
	const shown = $derived(items.filter((c) => c.file.path.toLowerCase().includes(query)));
	const prefix = $derived(
		items.every((c) => c.file.path.startsWith('BepInEx/config/')) ? 'BepInEx/config/' : ''
	);

	function setMany(rows: ConfigChoice[], checked: boolean) {
		const names = new Set(rows.map((c) => c.file.path));
		change(items.map((c) => (names.has(c.file.path) ? { ...c, included: checked } : c)));
	}
</script>

<div class="ln-space ln-config-tree">
	<div class="ln-row ln-between ln-wrap">
		<span class="ln-small ln-secondary"
			>{tr('Выбрано', 'Selected')}
			{selected.length} / {items.length} · {bytes(
				selected.reduce((n, c) => n + c.file.fileSize, 0)
			)}</span
		>
		{#if items.length > 6 || filter}
			<input
				class="ln-grow"
				type="search"
				aria-label={tr('Поиск конфигов', 'Search config files')}
				placeholder={tr('Найти файл…', 'Find a file…')}
				bind:value={filter}
			/>
		{/if}
	</div>
	{#if shown.length}
		<FileTree
			items={shown}
			maxHeight="sm"
			title={query ? tr('Все найденные', 'All matches') : prefix || tr('Все файлы', 'All files')}
			getPath={(c) =>
				query ? c.file.path.replaceAll('/', ' › ') : c.file.path.slice(prefix.length)}
			getSize={(c) => c.file.fileSize}
			get={(c) => c.included}
			set={(row, checked) => setMany([row], checked)}
			{setMany}
		/>
	{:else}
		<p class="ln-tip">{tr('Файлы не найдены.', 'No matching files.')}</p>
	{/if}
</div>
