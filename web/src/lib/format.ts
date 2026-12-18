const UNITS = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];

/** 1536 → "1,5 KiB". */
export function formatBytes(n: number): string {
	if (!Number.isFinite(n) || n < 0) return '–';
	let v = n;
	let i = 0;
	while (v >= 1024 && i < UNITS.length - 1) {
		v /= 1024;
		i++;
	}
	return `${i === 0 ? v : v.toFixed(v < 10 ? 1 : 0)} ${UNITS[i]}`.replace('.', ',');
}

export function formatRate(bps: number): string {
	return `${formatBytes(bps)}/s`;
}

export function formatPct(p: number): string {
	return Number.isFinite(p) ? `${p.toFixed(p < 10 ? 1 : 0).replace('.', ',')} %` : '–';
}

/** Segundos Unix → fecha y hora local; "–" si no hay. */
export function formatTime(ts: number | null | undefined): string {
	return ts ? new Date(ts * 1000).toLocaleString('es') : '–';
}
