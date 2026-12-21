<script lang="ts">
	import { onMount } from 'svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { can } from '#lib/session.svelte.ts';
	import { api, ApiError, errorText, type Quota, type QuotaView } from '#lib/api/client.ts';

	type K = keyof Quota;
	const rows: { k: K; label: 'quota.vcpus' | 'quota.memory' | 'quota.disk' }[] = [
		{ k: 'vcpus', label: 'quota.vcpus' },
		{ k: 'memory_mb', label: 'quota.memory' },
		{ k: 'disk_gb', label: 'quota.disk' }
	];

	let view = $state<QuotaView | null>(null);
	// Lo que se escribe; vacío = sin límite.
	let form = $state<Record<K, number | null>>({ vcpus: null, memory_mb: null, disk_gb: null });
	let errs = $state<string[]>([]);
	let busy = $state(false);
	let ok = $state(false);

	function show(v: QuotaView) {
		view = v;
		for (const r of rows) form[r.k] = v.quota[r.k] ?? null;
	}

	onMount(() => {
		api<QuotaView>('GET', '/api/quota').then(show, (e) => (errs = [errorText(e)]));
	});

	async function save(e: SubmitEvent) {
		e.preventDefault();
		errs = [];
		ok = false;
		busy = true;
		const body: Quota = {};
		// Un campo number vacío llega como null (o '' según el navegador): sin límite.
		for (const r of rows) if (typeof form[r.k] === 'number') body[r.k] = form[r.k];
		try {
			show(await api<QuotaView>('PUT', '/api/quota', body));
			ok = true;
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) errs = e.fields.map((f) => f.message);
			else errs = [errorText(e)];
		}
		busy = false;
	}
</script>

<svelte:head><title>{t('nav.quota')} · Nidal</title></svelte:head>

<h1 class="mb-4">{t('quota.title')}</h1>
<section class="card">
	<p class="mb-3 text-sm text-slate-600">{t('quota.intro')}</p>
	{#if view}
		<form onsubmit={save}>
			<div class="table-wrap mb-2">
				<table class="text-sm">
					<thead><tr class="text-left text-slate-600"><th class="py-1 pr-4 font-normal"><span class="sr-only">{t('quota.resource')}</span></th><th class="py-1 pr-4 font-normal">{t('quota.used')}</th><th class="py-1 pr-4 font-normal">{t('quota.limit')}</th></tr></thead>
					<tbody>
						{#each rows as r (r.k)}
							{@const max = view.quota[r.k]}
							<tr>
								<th scope="row" class="py-1 pr-4 text-left font-normal">{t(r.label)}</th>
								<td class="py-1 pr-4 tabular-nums" class:text-red-400={max != null && view.used[r.k] > max}>{view.used[r.k]}{max != null ? ` / ${max}` : ''}</td>
								<td class="py-1 pr-4"><input class="input w-32" type="number" min="1" bind:value={form[r.k]} placeholder={t('quota.none')} disabled={!can('Sys.Modify')} aria-label={t('quota.limitOf', { what: t(r.label) })} /></td>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
			{#each errs as m (m)}<p class="text-sm text-red-400">{m}</p>{/each}
			{#if can('Sys.Modify')}
				<div class="mt-2 flex items-center gap-2">
					<button class="btn btn-primary" disabled={busy}>{t('common.save')}</button>
					{#if ok}<span class="text-sm text-slate-600" role="status">{t('quota.saved')}</span>{/if}
				</div>
			{/if}
		</form>
	{:else}
		{#each errs as m (m)}<p class="text-sm text-red-400">{m}</p>{/each}
	{/if}
</section>
