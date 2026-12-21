<script lang="ts">
	import { onMount } from 'svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import { api, ApiError, errorText, type Firewall } from '#lib/api/client.ts';

	// warnNoAccept: avisar si se activa sin ninguna regla que permita (en una VM lo corta todo).
	let { url, warnNoAccept = false }: { url: string; warnNoAccept?: boolean } = $props();

	let fw = $state<Firewall>({ enabled: false, rules: [] });
	let saved = $state('');
	let errs = $state<string[]>([]);
	let busy = $state(false);

	onMount(() => {
		api<Firewall>('GET', url).then((x) => { fw = x; saved = JSON.stringify(x); }, (e) => (errs = [errorText(e)]));
	});

	function addRule() {
		fw.rules.push({ action: 'accept', proto: 'tcp', port: '', source: '', comment: '' });
	}

	function moveRule(i: number, d: number) {
		const [r] = fw.rules.splice(i, 1);
		fw.rules.splice(i + d, 0, r);
	}

	async function save(e: SubmitEvent) {
		e.preventDefault();
		errs = [];
		if (warnNoAccept && fw.enabled && !fw.rules.some((r) => r.action === 'accept') && !confirm(t('vmd.fwNoAccept'))) return;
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

<form onsubmit={save}>
	<label class="mb-3 flex items-center gap-2"><input type="checkbox" bind:checked={fw.enabled} /> {t('vmd.fwEnabled')}</label>
	{#if fw.rules.length}
		<div class="table-wrap mb-2">
			<table class="w-full text-sm">
				<thead><tr class="text-left text-slate-600"><th class="py-1 pr-2 font-normal">{t('vmd.action')}</th><th class="py-1 pr-2 font-normal">{t('vmd.proto')}</th><th class="py-1 pr-2 font-normal">{t('vmd.port')}</th><th class="py-1 pr-2 font-normal">{t('bk.origin')}</th><th class="py-1 pr-2 font-normal">{t('vmd.comment')}</th><th><span class="sr-only">{t('vmd.orderCol')}</span></th></tr></thead>
				<tbody>
					{#each fw.rules as r, i (i)}
						<tr>
							<td class="py-1 pr-2"><select class="input w-28" bind:value={r.action} aria-label={t('vmd.ruleAction', { n: i + 1 })}><option value="accept">{t('vmd.allow')}</option><option value="drop">{t('vmd.block')}</option></select></td>
							<td class="py-1 pr-2"><select class="input w-32" bind:value={r.proto} aria-label={t('vmd.ruleProto', { n: i + 1 })}><option value="tcp">TCP</option><option value="udp">UDP</option><option value="icmp">Ping (ICMP)</option><option value="any">{t('vmd.anyProto')}</option></select></td>
							<td class="py-1 pr-2"><input class="input w-28" bind:value={r.port} disabled={r.proto !== 'tcp' && r.proto !== 'udp'} placeholder={t('vmd.allPorts')} aria-label={t('vmd.rulePort', { n: i + 1 })} /></td>
							<td class="py-1 pr-2"><input class="input w-40" bind:value={r.source} placeholder={t('vmd.anySource')} aria-label={t('vmd.ruleSource', { n: i + 1 })} /></td>
							<td class="py-1 pr-2"><input class="input" bind:value={r.comment} aria-label={t('vmd.ruleComment', { n: i + 1 })} /></td>
							<td class="py-1 whitespace-nowrap">
								<button type="button" class="btn" disabled={i === 0} onclick={() => moveRule(i, -1)} aria-label={t('vmd.ruleUp', { n: i + 1 })}>↑</button>
								<button type="button" class="btn" disabled={i === fw.rules.length - 1} onclick={() => moveRule(i, 1)} aria-label={t('vmd.ruleDown', { n: i + 1 })}>↓</button>
								<button type="button" class="btn btn-danger" onclick={() => fw.rules.splice(i, 1)} aria-label={t('vmd.ruleRemove', { n: i + 1 })}>{t('users.remove')}</button>
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
	{/if}
	{#each errs as m (m)}<p class="text-sm text-red-400">{m}</p>{/each}
	<div class="mt-2 flex flex-wrap items-center gap-2">
		<button type="button" class="btn" onclick={addRule}>{t('vmd.addRule')}</button>
		<button class="btn btn-primary" disabled={busy || JSON.stringify(fw) === saved}>{t('vmd.saveApply')}</button>
		{#if JSON.stringify(fw) !== saved}<span class="text-sm text-amber-400">{t('vmd.unsaved')}</span>{/if}
	</div>
	<p class="mt-2 text-xs text-slate-600">{t('vmd.port')}: <code>22</code> {t('vmd.orRange')} <code>8000-8100</code>. {t('bk.origin')}: {t('vmd.sourceHelp')} <code>192.168.1.0/24</code>.</p>
</form>
