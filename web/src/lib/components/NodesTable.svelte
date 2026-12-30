<script lang="ts">
	import type { NodeEntry } from '#lib/api/client.ts';
	import { formatBytes, formatPct, formatTime, formatUptime } from '#lib/format.ts';
	import { t } from '#lib/i18n/index.svelte.ts';
	import UsageBar from './UsageBar.svelte';

	let { nodes, showId = false }: { nodes: NodeEntry[]; showId?: boolean } = $props();
	const pct = (used: number, total: number) => (total ? (used / total) * 100 : 0);
</script>

{#snippet bar(value: number, label: string, title: string)}
	<div class="flex min-w-28 items-center gap-2" {title}>
		<UsageBar pct={value} {label} /><span class="w-12 shrink-0 text-right text-xs">{formatPct(value)}</span>
	</div>
{/snippet}

<table>
	<thead>
		<tr>
			<th>{t('col.name')}</th>
			{#if showId}<th>Id</th>{/if}
			<th>{t('nodes.address')}</th><th>{t('col.state')}</th><th>CPU</th><th>{t('dash.memory')}</th><th>{t('dash.disk')}</th><th>{t('nodes.uptime')}</th><th>VMs</th>
		</tr>
	</thead>
	<tbody>
		{#each nodes as n (n.id)}
			{@const u = n.usage}
			<tr>
				<td><a class="link" href="/nodes/{encodeURIComponent(n.id)}">{n.name}</a></td>
				{#if showId}<td><code>{n.id}</code></td>{/if}
				<td>{n.url ?? t('nodes.thisHost')}</td>
				<td>
					{#if n.online}
						<span class="inline-flex items-center gap-1.5 rounded-full bg-green-100 px-2 py-0.5 text-xs font-medium text-green-900"
							><span class="h-1.5 w-1.5 rounded-full bg-green-500" aria-hidden="true"></span>{t('nodes.online')}</span
						>
					{:else}
						<span class="inline-flex items-center gap-1.5 rounded-full bg-red-100 px-2 py-0.5 text-xs font-medium text-red-900"
							><span class="h-1.5 w-1.5 rounded-full bg-red-500" aria-hidden="true"></span>{t('nodes.downSince')} {formatTime(n.down_since)}</span
						>
					{/if}
					{#if n.no_kvm}<span class="rounded-full bg-red-100 px-2 py-0.5 text-xs font-medium text-red-900">{t('nodes.noKvm')}</span>{/if}
					{#if n.low_disk}<span class="rounded-full bg-amber-100 px-2 py-0.5 text-xs font-medium text-amber-900">{t('nodes.lowDisk')}</span>{/if}
					{#if n.low_memory}<span class="rounded-full bg-amber-100 px-2 py-0.5 text-xs font-medium text-amber-900">{t('nodes.lowMemory')}</span>{/if}
				</td>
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
