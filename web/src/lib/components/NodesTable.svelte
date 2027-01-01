<script lang="ts">
	import type { NodeEntry } from '#lib/api/client.ts';
	import { formatBytes, formatPct, formatTime, formatUptime } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import StateDot from './StateDot.svelte';
	import UsageBar from './UsageBar.svelte';

	let { nodes, showId = false }: { nodes: NodeEntry[]; showId?: boolean } = $props();
	const pct = (used: number, total: number) => (total ? (used / total) * 100 : 0);
</script>

{#snippet bar(value: number, label: string, title: string)}
	<div class="flex min-w-28 items-center gap-2" {title}>
		<UsageBar pct={value} {label} /><span class="w-12 shrink-0 text-right text-xs">{formatPct(value)}</span>
	</div>
{/snippet}

<table class="[&_th]:whitespace-normal">
	<thead>
		<tr>
			<th>{t('col.name')}</th>
			{#if showId}<th>Id</th>{/if}
			<th>{t('nodes.address')}</th><th>CPU</th><th>{t('dash.memory')}</th><th>{t('dash.disk')}</th><th>{t('nodes.uptime')}</th><th>{t('col.machines')}</th>
		</tr>
	</thead>
	<tbody>
		{#each nodes as n (n.id)}
			{@const u = n.usage}
			<tr>
				<td>
					<StateDot state={n.online ? 'running' : 'error'} text={t(n.online ? 'nodes.online' : 'nodes.offline')} /> <a class="link" href="/nodes/{encodeURIComponent(n.id)}">{n.name}</a>
					<div class="w-max max-w-44 text-xs whitespace-normal">
						{#if !n.online}<p class="text-red-800">{t('nodes.downSince')} {formatTime(n.down_since)}</p>{/if}
						{#if n.no_kvm}<p class="text-red-800">{t('nodes.noKvm')}</p>{/if}
						{#if n.low_disk}<p class="text-amber-800">{t('nodes.lowDisk')}</p>{/if}
						{#if n.low_memory}<p class="text-amber-800">{t('nodes.lowMemory')}</p>{/if}
					</div>
				</td>
				{#if showId}<td><code>{n.id}</code></td>{/if}
				<td>{n.url ?? t('nodes.thisHost')}</td>
				{#if u}
					{@const of = (used: number, total: number) => `${formatBytes(used)} / ${formatBytes(total)}`}
					<td>{@render bar(u.cpu_pct, `${t('dash.cpuUse')}: ${n.name}`, u.cpus ? `${u.cpus} CPU` : '')}</td>
					<td>{@render bar(pct(u.mem_used_bytes, u.mem_total_bytes), `${t('dash.memUse')}: ${n.name}`, of(u.mem_used_bytes, u.mem_total_bytes))}</td>
					<td>{@render bar(pct(u.disk_used_bytes, u.disk_total_bytes), `${t('dash.diskUse')}: ${n.name}`, of(u.disk_used_bytes, u.disk_total_bytes))}</td>
					<td>{u.uptime_secs ? formatUptime(u.uptime_secs) : '–'}</td>
				{:else}
					<td>–</td><td>–</td><td>–</td><td>–</td>
				{/if}
				<td>{n.instances}</td>
			</tr>
		{/each}
	</tbody>
</table>
