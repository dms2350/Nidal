<script lang="ts">
	import { page } from '$app/state';
	import { api, errorText, type PciDevice } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	let node = $derived(page.url.searchParams.get('node') ?? 'local');
	let devices = $state.raw<PciDevice[] | null>(null);
	let error = $state<string | null>(null);

	$effect(() => {
		const id = node;
		devices = null;
		error = null;
		api<PciDevice[]>('GET', `/api/nodes/${encodeURIComponent(id)}/pci`).then(
			(list) => id === node && (devices = list),
			(e) => id === node && (error = errorText(e))
		);
	});
</script>

<svelte:head><title>{t('nav.pci')} · Nidal</title></svelte:head>

<h1 class="mb-1">{t('nav.pci')}</h1>
<p class="mb-4 text-sm text-slate-600">{t('pci.intro')}</p>
<ErrorBanner message={error} />
{#if devices?.length && devices.every((d) => d.iommu_group == null)}<p class="card mt-3 text-sm text-amber-800">{t('pci.noIommu')}</p>{/if}

<section class="card table-wrap mt-3" aria-label={t('nav.pci')}>
	<table>
		<thead><tr><th>{t('pci.address')}</th><th>{t('pci.device')}</th><th>{t('pci.driver')}</th><th>{t('pci.group')}</th><th>{t('node.use')}</th></tr></thead>
		<tbody>
			{#each devices ?? [] as d (d.address)}
				<tr>
					<td><code>{d.address}</code><div class="text-xs text-slate-600">{d.id}</div></td>
					<td class="whitespace-normal">{[d.vendor, d.name].filter(Boolean).join(' · ') || d.id}{#if d.class}<div class="text-xs text-slate-600">{d.class}</div>{/if}</td>
					<td>{d.driver || '–'}</td>
					<td>{d.iommu_group ?? '–'}</td>
					<td>{d.in_use ? t('hw.usbInUse') : '–'}</td>
				</tr>
			{:else}
				<tr><td colspan="5" class="text-center text-slate-600">{error ? '–' : t(devices ? 'pci.none' : 'layout.loading')}</td></tr>
			{/each}
		</tbody>
	</table>
</section>
