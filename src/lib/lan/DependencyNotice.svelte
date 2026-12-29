<script lang="ts">
	import * as net from '$lib/api/lan';
	import { tr, readable } from './ui';
	import Glyph from './Glyph.svelte';

	let {
		input,
		apply,
		busy = false
	}: {
		input: net.Draft | net.Manifest;
		apply?: (item: net.PublicMod) => void;
		busy?: boolean;
	} = $props();

	let report = $state.raw<net.DependencyReport | null>(null);
	let problem = $state('');
	let retry = $state(0);
	const snapshot = $derived(JSON.stringify(input));

	$effect(() => {
		const payload = snapshot;
		void retry;
		let current = true;
		problem = '';
		report = null;
		const timer = setTimeout(() => {
			void net
				.dependencyReport(JSON.parse(payload))
				.then((result) => {
					if (current) report = result;
				})
				.catch((error) => {
					if (current) problem = readable(error);
				});
		}, 120);
		return () => {
			current = false;
			clearTimeout(timer);
		};
	});
</script>

{#if problem || report?.issues.length || report?.unchecked}
	<div
		class="ln-deps ln-space"
		class:ln-caution={!!report?.issues.length}
		class:ln-tip={!report?.issues.length}
		role="status"
	>
		<div class="ln-row ln-between">
			{#if report?.issues.length}
				<b>{tr('Проверьте зависимости', 'Check dependencies')} · {report.issues.length}</b>
			{:else}
				<span class="ln-grow"
					>{problem
						? tr('Не удалось проверить зависимости.', 'Could not check dependencies.')
						: tr(
								'Не все зависимости удалось проверить.',
								'Some dependencies could not be checked.'
							)}</span
				>
			{/if}
			<button class="ln-link" type="button" disabled={busy} onclick={() => retry++}>
				<Glyph name="refresh" size={15} />{tr('Проверить ещё раз', 'Recheck')}
			</button>
		</div>
		{#if report?.issues.length}
			<div class="ln-deps-list">
				{#each report.issues as issue (issue.dependency)}
					{@const item = issue.suggestion}
					<div class="ln-row ln-wrap ln-dep">
						<div class="ln-grow">
							<b>{issue.dependency}</b>
							<small
								>{issue.disabled ? tr('Выключена', 'Disabled') : tr('Отсутствует', 'Missing')} · {tr(
									'Требуется для',
									'Required by'
								)}
								{issue.requiredBy.join(', ')}</small
							>
						</div>
						{#if item && apply}
							<button
								type="button"
								class="ln-btn small"
								disabled={busy}
								onclick={() => apply?.({ ...item, source: 'Thunderstore' })}
							>
								<Glyph name={issue.disabled ? 'check' : 'plus'} size={15} />{issue.disabled
									? tr('Включить', 'Enable')
									: tr('Добавить', 'Add')}
							</button>
						{/if}
					</div>
				{/each}
			</div>
			<p>
				{apply
					? tr(
							'Можно опубликовать как есть. Без зависимостей некоторые моды могут не работать.',
							'You can publish as is. Some mods may not work without their dependencies.'
						)
					: tr(
							'Можно собрать профиль как есть. Без зависимостей некоторые моды могут не работать.',
							'You can create the profile as is. Some mods may not work without their dependencies.'
						)}
			</p>
			{#if apply && report.issues.some((i) => !i.suggestion)}
				<p class="ln-tip">
					{tr(
						'Часть зависимостей не найдена в каталоге Thunderstore. Обновите каталог или добавьте их в исходный профиль.',
						'Some dependencies were not found in the Thunderstore catalog. Refresh it or add them to the source profile.'
					)}
				</p>
			{/if}
		{/if}
		{#if problem}<span class="ln-tip">{problem}</span>{/if}
		{#if report?.unchecked}<span class="ln-tip"
				>{tr('Нет метаданных модов', 'Mods with missing metadata')} · {report.unchecked}</span
			>{/if}
	</div>
{/if}
