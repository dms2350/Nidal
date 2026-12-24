<script lang="ts">
	import { api, errorText, type NodePoint } from '#lib/api/client.ts';
	import { PERIODS, pick, type Period } from '#lib/chart.ts';
	import Chart from '#lib/components/Chart.svelte';
	import PeriodPicker from '#lib/components/PeriodPicker.svelte';
	import { t } from '#lib/i18n/index.svelte.ts';

	/** `memTotal` en bytes. */
	let { id, memTotal, onerror }: { id: string; memTotal: number; onerror: (message: string) => void } = $props();

	let period = $state<Period>('hour');
	let peaks = $state(false);
	let points = $state.raw<NodePoint[]>([]);
	let range = $derived(period === 'hour' ? undefined : PERIODS[period]);

	$effect(() => {
		const path = `/api/nodes/${encodeURIComponent(id)}/metrics?period=${period}&max=${peaks}`;
		let stale = false;
		points = [];
		const load = async () => {
			try {
				const list = await api<NodePoint[]>('GET', path);
				if (!stale) points = list;
			} catch (e) {
				if (!stale) onerror(errorText(e));
			}
		};
		load();
		// Lo guardado crece cada 5 minutos.
		const timer = setInterval(load, period === 'hour' ? 10_000 : 60_000);
		return () => {
			stale = true;
			clearInterval(timer);
		};
	});
</script>

<PeriodPicker bind:period bind:peaks empty={!points.length} />
<section class="mt-4 grid gap-4 lg:grid-cols-2" aria-label={t('dash.charts')}>
	<div class="card">
		<Chart {range} title="CPU" unit="pct" series={[
			{ label: t('node.use'), samples: pick(points, (p) => p.cpu_pct) },
			{ label: t('node.iowait'), color: 'amber', samples: pick(points, (p) => p.io_pct) }
		]} />
	</div>
	<div class="card"><Chart {range} title={t('node.load')} unit="number" series={[{ label: t('node.load'), samples: pick(points, (p) => p.load1) }]} /></div>
	<div class="card">
		<Chart {range} title={t('dash.memory')} unit="bytes" max={memTotal} series={[
			{ label: t('dash.used'), color: 'violet', samples: pick(points, (p) => p.mem_bytes) },
			{ label: t('node.swap'), color: 'amber', samples: pick(points, (p) => p.swap_bytes) }
		]} />
	</div>
	<div class="card">
		<Chart {range} title={t('new.network')} unit="rate" series={[
			{ label: t('vmd.received'), color: 'emerald', samples: pick(points, (p) => p.net_rx_bps) },
			{ label: t('vmd.sent'), color: 'sky', samples: pick(points, (p) => p.net_tx_bps) }
		]} />
	</div>
</section>
