<script lang="ts">
	import Actions from './Actions.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';
	import type { FirewallList, FirewallRule } from '#lib/api/client.ts';
	import { newRule, SERVICES, serviceRules } from '#lib/firewall.ts';

	/** Reglas del cortafuegos, para editar. Con `lists`, propone esas listas de direcciones. */
	let { rules = $bindable(), lists }: { rules: FirewallRule[]; lists: FirewallList[] } = $props();

	// La dirección es el origen en las de entrada y el destino en las de salida.
	function setDirection(r: FirewallRule, d: FirewallRule['direction']) {
		if (d === r.direction) return;
		r.direction = d;
		[r.source, r.dest] = [r.dest, r.source];
	}

	function moveRule(i: number, d: number) {
		const [r] = rules.splice(i, 1);
		rules.splice(i + d, 0, r);
	}

	function addService(e: Event & { currentTarget: HTMLSelectElement }) {
		rules.push(...serviceRules(e.currentTarget.value));
		e.currentTarget.value = '';
	}
</script>

<datalist id="fw-lists">{#each lists as l (l.name)}<option value="@{l.name}">{l.comment}</option>{/each}</datalist>
{#if rules.length}
	<div class="table-wrap mb-2">
		<table class="w-full text-sm">
			<thead><tr class="text-left text-slate-600"><th class="py-1 pr-2 font-normal">{t('vmd.fwEnabled')}</th><th class="py-1 pr-2 font-normal">{t('vmd.direction')}</th><th class="py-1 pr-2 font-normal">{t('vmd.action')}</th><th class="py-1 pr-2 font-normal">{t('vmd.proto')}</th><th class="py-1 pr-2 font-normal">{t('vmd.port')}</th><th class="py-1 pr-2 font-normal">{t('vmd.sourceDest')}</th></tr></thead>
			<tbody>
				{#each rules as r, i (i)}
					<!-- Comentario y botones, en una segunda línea: en la misma quedarían fuera de la vista. -->
					<tr class={['[&>td]:border-b-0', !r.enabled && 'opacity-60']}>
						<td class="py-1 pr-2 text-center"><input type="checkbox" bind:checked={r.enabled} aria-label={t('vmd.ruleEnabled', { n: i + 1 })} /></td>
						<td class="py-1 pr-2"><select class="input w-28" bind:value={() => r.direction, (d) => setDirection(r, d)} aria-label={t('vmd.ruleDirection', { n: i + 1 })}><option value="in">{t('vmd.dirIn')}</option><option value="out">{t('vmd.dirOut')}</option></select></td>
						<td class="py-1 pr-2"><select class="input w-28" bind:value={r.action} aria-label={t('vmd.ruleAction', { n: i + 1 })}><option value="accept">{t('vmd.allow')}</option><option value="drop">{t('vmd.block')}</option></select></td>
						<td class="py-1 pr-2"><select class="input w-32" bind:value={r.proto} aria-label={t('vmd.ruleProto', { n: i + 1 })}><option value="tcp">TCP</option><option value="udp">UDP</option><option value="icmp">Ping (ICMP)</option><option value="any">{t('vmd.anyProto')}</option></select></td>
						<td class="py-1 pr-2"><input class="input w-28" bind:value={r.port} disabled={r.proto !== 'tcp' && r.proto !== 'udp'} placeholder={t('vmd.allPorts')} aria-label={t('vmd.rulePort', { n: i + 1 })} /></td>
						<td class="py-1 pr-2">
							{#if r.direction === 'out'}
								<input class="input w-40" bind:value={r.dest} list="fw-lists" placeholder={t('vmd.anySource')} aria-label={t('vmd.ruleDest', { n: i + 1 })} />
							{:else}
								<input class="input w-40" bind:value={r.source} list="fw-lists" placeholder={t('vmd.anySource')} aria-label={t('vmd.ruleSource', { n: i + 1 })} />
							{/if}
						</td>
					</tr>
					<tr>
						<td colspan="4" class="pt-0"><input class="input" placeholder={t('vmd.comment')} bind:value={r.comment} aria-label={t('vmd.ruleComment', { n: i + 1 })} /></td>
						<td colspan="2" class="pt-0 whitespace-nowrap">
							<Actions
								of={String(i + 1)}
								items={[
									{ icon: 'up', label: t('actions.up'), name: t('vmd.ruleUp', { n: i + 1 }), disabled: i === 0, run: () => moveRule(i, -1) },
									{ icon: 'down', label: t('actions.down'), name: t('vmd.ruleDown', { n: i + 1 }), disabled: i === rules.length - 1, run: () => moveRule(i, 1) },
									{ icon: 'copy', label: t('vmd.copy'), name: t('vmd.ruleCopy', { n: i + 1 }), run: () => rules.splice(i + 1, 0, { ...r }) },
									{ icon: 'trash', label: t('users.remove'), name: t('vmd.ruleRemove', { n: i + 1 }), danger: true, run: () => rules.splice(i, 1) }
								]}
							/>
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
{/if}
<div class="flex flex-wrap items-center gap-2">
	<button type="button" class="btn" onclick={() => rules.push(newRule())}>{t('vmd.addRule')}</button>
	<select class="input w-auto" onchange={addService} aria-label={t('vmd.addService')}>
		<option value="">{t('vmd.addService')}</option>
		{#each SERVICES as [name] (name)}<option value={name}>{name}</option>{/each}
	</select>
</div>
<p class="mt-2 text-xs text-slate-600">{t('vmd.port')}: <code>22</code> {t('vmd.orRange')} <code>8000-8100</code>. {t('vmd.sourceDest')}: {t('vmd.sourceHelp')} <code>192.168.1.0/24</code>, {t('vmd.orList')} <code>@oficina</code>. {t('vmd.fwOutHelp')}</p>
