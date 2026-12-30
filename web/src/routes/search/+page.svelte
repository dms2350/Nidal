<script lang="ts">
	import Tag from '#lib/components/Tag.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { afterNavigate } from '$app/navigation';
	import { api, errorText, type BackupStore, type Instance, type NetworkView, type NodeEntry } from '#lib/api/client.ts';
	import ErrorBanner from '#lib/components/ErrorBanner.svelte';
	import StateBadge from '#lib/components/StateBadge.svelte';
	import { can } from '#lib/session.svelte.ts';
	import { searchRows } from '#lib/search.ts';

	let nodes = $state<NodeEntry[]>([]);
	let vms = $state<Instance[]>([]);
	let networks = $state<NetworkView[]>([]);
	let stores = $state<BackupStore[]>([]);
	let q = $state('');
	// La barra superior busca con `?q=`, también estando ya aquí.
	afterNavigate(() => (q = page.url.searchParams.get('q') ?? ''));
	let error = $state<string | null>(null);
	let rows = $derived(searchRows(nodes, vms, q, networks, stores));

	onMount(async () => {
		try {
			[nodes, vms, networks, stores] = await Promise.all([
				can('Sys.Audit') ? api<NodeEntry[]>('GET', '/api/nodes') : Promise.resolve([]),
				api<Instance[]>('GET', '/api/instances'),
				api<NetworkView[]>('GET', '/api/networks'),
				can('Datastore.Audit') ? api<BackupStore[]>('GET', '/api/backup-stores') : Promise.resolve([])
			]);
		} catch (e) {
			error = errorText(e);
		}
	});
	const disk = (v: Instance) => v.disk_gb + v.data_disks.reduce((s, d) => s + d.size_gb, 0);
</script>

<svelte:head><title>{t('nav.search')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('nav.search')}</h1>
<ErrorBanner message={error} />
<label class="mb-3 block max-w-md">
	<span class="sr-only">{t('search.filter')}</span>
	<input type="search" class="w-full" placeholder={t('search.placeholder')} bind:value={q} />
</label>
<div class="card table-wrap">
	<table>
		<thead>
			<tr><th>{t('task.kind')}</th><th>{t('col.name')}</th><th>{t('col.node')}</th><th>{t('col.state')}</th><th>vCPU</th><th>RAM</th><th>{t('col.disk')}</th><th>{t('col.tags')}</th></tr>
		</thead>
		<tbody>
			{#each rows as r (r.kind + r.id)}
				<tr>
					<td>{t(`search.kind.${r.kind}`)}</td>
					<td><a class="link" href={r.href}>{r.name}</a></td>
					<td>{r.node}</td>
					{#if r.vm}
						<td><StateBadge state={r.vm.observed_state} /></td>
						<td>{r.vm.vcpus}</td>
						<td>{r.vm.memory_mb} MiB</td>
						<td>{disk(r.vm)} GB</td>
						<td>{#each r.vm.tags as tag (tag)}<span class="mr-1"><Tag {tag} /></span>{/each}</td>
					{:else if r.kind !== 'node'}
						<td colspan="5"></td>
					{:else}
						<td colspan="5" class="text-slate-500">{t(r.vms === 1 ? 'search.vm' : 'search.vms', { n: r.vms ?? 0 })}</td>
					{/if}
				</tr>
			{:else}
				<tr><td colspan="8" class="text-slate-500">{t('search.none')}</td></tr>
			{/each}
		</tbody>
	</table>
</div>
