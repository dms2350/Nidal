import type { NodeEntry } from '#lib/api/client.ts';

/** Suma de los nodos que responden. `cpu` es el uso medio (0 a 100), según las CPUs de cada nodo. */
export function sumUsage(nodes: NodeEntry[]) {
	const s = { measured: 0, cpus: 0, cpu: 0, memUsed: 0, memTotal: 0, diskUsed: 0, diskTotal: 0 };
	let busy = 0;
	for (const { usage: u } of nodes) {
		if (!u) continue;
		s.measured++;
		s.cpus += u.cpus;
		busy += u.cpu_pct * u.cpus;
		s.memUsed += u.mem_used_bytes;
		s.memTotal += u.mem_total_bytes;
		s.diskUsed += u.disk_used_bytes;
		s.diskTotal += u.disk_total_bytes;
	}
	s.cpu = s.cpus ? busy / s.cpus : 0;
	return s;
}

/** Un nodo caído es un error; poco espacio en alguno o VMs con error, un aviso. */
export function health(nodes: NodeEntry[], vmsInError: number): 'ok' | 'warning' | 'error' {
	if (nodes.some((n) => !n.online)) return 'error';
	return vmsInError || nodes.some((n) => n.low_disk || n.low_memory || n.no_kvm) ? 'warning' : 'ok';
}

/** Lo que se pega en el equipo que se une: dirección, token y CA de este Nidal. */
export function joinInfo(url: string, t: { token: string; ca?: string | null }): string {
	return btoa(JSON.stringify({ url: url.trim().replace(/\/+$/, ''), token: t.token, ca: t.ca }));
}

/** Dirección que lleva dentro, si es de `https`; si no, vacía. */
export function joinUrl(info: string): string {
	try {
		const { url } = JSON.parse(atob(info.replace(/\s+/g, '')));
		return new URL(url).protocol === 'https:' ? url : '';
	} catch {
		return '';
	}
}
