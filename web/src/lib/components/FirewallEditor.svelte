<script lang="ts">
	import { onMount } from 'svelte';
	import RulesTable from '#lib/components/RulesTable.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { api, ApiError, errorText, type Firewall, type FirewallGroup, type FirewallList } from '#lib/api/client.ts';

	// warnNoAccept: avisar si se activa sin ninguna regla que permita (en una VM lo corta todo).
	let { url, warnNoAccept = false }: { url: string; warnNoAccept?: boolean } = $props();

	let fw = $state<Firewall>({ enabled: false, rules: [], groups: [] });
	let groups = $state.raw<FirewallGroup[]>([]);
	let groupsLoaded = $state(false);
	let lists = $state.raw<FirewallList[]>([]);
	let saved = $state('');
	let errs = $state<string[]>([]);
	let busy = $state(false);

	onMount(() => {
		api<Firewall>('GET', url).then((x) => { fw = x; saved = JSON.stringify(x); }, (e) => (errs = [errorText(e)]));
		// Quien no puede cambiar el cortafuegos no los puede ver, y no le hacen falta.
		api<FirewallGroup[]>('GET', '/api/firewall/groups').then((x) => { groups = x; groupsLoaded = true; }, () => {});
		api<FirewallList[]>('GET', '/api/firewall/lists').then((x) => (lists = x), () => {});
	});

	const mine = $derived(fw.groups ?? []);
	const groupNames = $derived([...new Set([...groups.map((g) => g.name), ...mine])].sort());

	// Siempre por orden alfabético: es el orden en que se miran.
	function setGroup(name: string, on: boolean) {
		fw.groups = groupNames.filter((g) => (g === name ? on : mine.includes(g)));
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		errs = [];
		if (warnNoAccept && fw.enabled && !mine.length && !fw.rules.some((r) => r.enabled && r.action === 'accept' && r.direction !== 'out') && !confirm(t('vmd.fwNoAccept'))) return;
		busy = true;
		try {
			fw = await api<Firewall>('PUT', url, fw);
			saved = JSON.stringify(fw);
		} catch (e) {
			if (e instanceof ApiError && e.fields.length) errs = e.fields.map((f) => f.message);
			else errs = [errorText(e)];
		}
		busy = false;
	}
</script>

<!-- Sin las reglas guardadas a la vista no hay formulario: guardarlo vacío las borraría. -->
{#if saved}
	<form onsubmit={save}>
		<label class="mb-3 flex items-center gap-2"><input type="checkbox" bind:checked={fw.enabled} /> {t('vmd.fwEnabled')}</label>
		<RulesTable bind:rules={fw.rules} {lists} />
		{#if groups.length || mine.length}
			<fieldset class="mt-3">
				<legend class="text-sm font-medium">{t('fwg.title')}</legend>
				<p class="text-xs text-slate-600">{t('fwg.useHelp')}</p>
				{#each groupNames as g (g)}
					{@const known = groups.find((x) => x.name === g)}
					<label class="mt-1 flex items-baseline gap-2 text-sm"><input type="checkbox" bind:checked={() => mine.includes(g), (on) => setGroup(g, on)} /> <span><strong>{g}</strong>{#if !known && groupsLoaded} ({t('fwg.missing')}){:else if known?.comment}: {known.comment}{/if}</span></label>
				{/each}
			</fieldset>
		{/if}
		{#each errs as m (m)}<p class="text-sm text-red-400">{m}</p>{/each}
		<div class="mt-2 flex flex-wrap items-center gap-2">
			<button class="btn btn-primary" disabled={busy || JSON.stringify(fw) === saved}>{t('vmd.saveApply')}</button>
			{#if JSON.stringify(fw) !== saved}<span class="text-sm text-amber-400">{t('vmd.unsaved')}</span>{/if}
		</div>
	</form>
{:else}
	{#each errs as m (m)}<p class="text-sm text-red-400">{m}</p>{/each}
{/if}
