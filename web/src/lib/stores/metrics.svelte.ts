// Un único EventSource compartido por todas las páginas; guarda hasta 720 puntos por serie.
import {
	api,
	type HostPoint,
	type Point,
	type Snapshot
} from '#lib/api/client.ts';
import { appendCapped, mergeSeries } from '#lib/chart.ts';

class MetricsStore {
	host = $state.raw<HostPoint[]>([]);
	vms = $state.raw<Record<string, Point[]>>({});
	live = $state(false);
	#source: EventSource | null = null;
	#users = 0;
	#loaded = new Set<string>();

	/** Cada página que lo usa llama a `start()` al montarse y a `stop()` al irse. */
	async start() {
		if (this.#users++ > 0) return;
		const source = new EventSource('/api/metrics/stream');
		this.#source = source;
		source.onopen = () => (this.live = true);
		// EventSource reconecta solo; mientras tanto la UI muestra "sin datos en vivo".
		source.onerror = () => (this.live = false);
		source.addEventListener('metrics', (e) => this.#apply(JSON.parse((e as MessageEvent).data)));
		try {
			this.host = mergeSeries(await api<HostPoint[]>('GET', '/api/node/metrics'), this.host);
		} catch {
			// sin historial: las gráficas empiezan vacías
		}
	}

	stop() {
		if (--this.#users > 0) return;
		this.#source?.close();
		this.#source = null;
		this.live = false;
		this.#loaded.clear();
	}

	/** Trae el historial de una VM (una sola vez por conexión). */
	async loadVm(id: string) {
		if (this.#loaded.has(id)) return;
		this.#loaded.add(id);
		try {
			const history = await api<Point[]>('GET', `/api/instances/${id}/metrics`);
			this.vms = { ...this.vms, [id]: mergeSeries(history, this.vms[id] ?? []) };
		} catch {
			this.#loaded.delete(id);
		}
	}

	#apply(s: Snapshot) {
		if (s.host) this.host = appendCapped(this.host, s.host);
		const vms = { ...this.vms };
		for (const [id, p] of Object.entries(s.vms)) vms[id] = appendCapped(vms[id] ?? [], p);
		this.vms = vms;
	}
}

export const metrics = new MetricsStore();
