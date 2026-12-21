<script lang="ts">
	import { t } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { api, errorText, type VolumeView } from '#lib/api/client.ts';
	import { formatBytes } from '#lib/format.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';

	let volumes = $state<VolumeView[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);

	onMount(async () => {
		try {
			volumes = await api<VolumeView[]>('GET', '/api/volumes');
		} catch (e) {
			error = errorText(e);
		}
		loaded = true;
	});
</script>

<svelte:head><title>{t('nav.disks')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.disks')}</h1>
<ErrorBanner message={error} />
<div class="card table-wrap mt-3">
	<table>
		<thead><tr><th>{t('col.instance')}</th><th>{t('disks.path')}</th><th>{t('col.size')}</th><th>{t('disks.base')}</th></tr></thead>
		<tbody>
			{#each volumes as v (v.id)}
				<tr>
					<td>{v.instance ?? '–'}</td>
					<td><code>{v.path}</code></td>
					<td>{formatBytes(v.size_bytes)}</td>
					<td>{v.base_image ?? t('disks.blank')}</td>
				</tr>
			{:else}
				<tr><td colspan="4" class="text-center text-slate-600">{#if loaded}{t('disks.none')} <a class="link" href="/vms/new">{t('nav.createVm')}</a>.{:else}{t('layout.loading')}{/if}</td></tr>
			{/each}
		</tbody>
	</table>
</div>
