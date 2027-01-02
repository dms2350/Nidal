import type { Instance, NicModel } from '#lib/api/client.ts';
import { dicts, i18n, t, type Key } from '#lib/i18n/index.svelte.ts';

/** Coma decimal en español, punto en inglés. */
const dec = (s: string) => (i18n.lang === 'es' ? s.replace('.', ',') : s);

// Las de siempre, de 1024 en 1024: 1 GB de RAM son 1024 MB, y un disco de 10 GB, 10 × 1024 MB.
const UNITS = ['B', 'KB', 'MB', 'GB', 'TB'];

/** La API da la RAM en MiB; la web la enseña y la pide en GB. */
export const toGb = (mb: number) => mb / 1024;
export const toMb = (gb: number) => Math.round(gb * 1024);

/** RAM en MiB → "1,5 GB", con dos decimales como mucho. */
export function formatRam(mb: number): string {
	return dec(`${Number(toGb(mb).toFixed(2))} GB`);
}

/** RAM con la que está encendida, o con la que se encenderá, en bytes. */
export const ramBytes = (vm: Pick<Instance, 'memory_mb' | 'booted_memory_mb'>) => (vm.booted_memory_mb ?? vm.memory_mb) * 1048576;

/** Lo usado de esa RAM. En una VM es lo que ocupa en el equipo, con lo propio de QEMU, que puede pasar del total: se corta
 * ahí. Un contenedor mide lo suyo.
 * shortcut: si se le bajó la RAM, su gráfica corta también lo de antes; guardar el total con cada punto si eso importa. */
export const ramUsed = (vm: Pick<Instance, 'memory_mb' | 'booted_memory_mb' | 'container'>, used: number) =>
	vm.container ? used : Math.min(used, ramBytes(vm));

/** ¿Ven todos los nodos los discos de este almacén? Los de `local` y los de un pool (`grupo/pool`), no. */
export function isSharedStore(store: string): boolean {
	return store !== 'local' && !store.includes('/');
}

/** 1536 → "1,5 KB". */
export function formatBytes(n: number): string {
	if (!Number.isFinite(n) || n < 0) return '–';
	let v = n;
	let i = 0;
	while (v >= 1024 && i < UNITS.length - 1) {
		v /= 1024;
		i++;
	}
	return dec(`${i === 0 ? Math.round(v) : v.toFixed(v < 10 ? 1 : 0)} ${UNITS[i]}`);
}

export function formatRate(bps: number): string {
	return `${formatBytes(bps)}/s`;
}

export function formatPct(p: number): string {
	return Number.isFinite(p) ? `${dec(p.toFixed(p < 10 ? 1 : 0))} %` : '–';
}

/** Segundos Unix → fecha y hora local; "–" si no hay. */
export function formatTime(ts: number | null | undefined): string {
	return ts ? new Date(ts * 1000).toLocaleString(i18n.lang) : '–';
}

/** Último día en que se puede entrar, para un campo de fecha; vacío si no caduca. */
export function lastDay(expiresAt: number | null | undefined): string {
	if (!expiresAt) return '';
	const d = new Date((expiresAt - 1) * 1000);
	return [d.getFullYear(), d.getMonth() + 1, d.getDate()].map((n) => String(n).padStart(2, '0')).join('-');
}

/** Al revés: la medianoche con la que acaba ese día. */
export function lastDayEnd(day: string): number | null {
	const [y, m, d] = day.split('-').map(Number);
	return day ? new Date(y, m - 1, d + 1).getTime() / 1000 : null;
}

/** Una VM allí donde se la nombra: «100 (web)». */
export const vmLabel = (vm: { number?: number | null; name: string }) => (vm.number == null ? vm.name : `${vm.number} (${vm.name})`);

/** Destino de una tarea; "–" si es el código de algo ya borrado. */
export function taskTarget(task: { target_name?: string | null; target_number?: number | null; target_id?: string | null }): string {
	if (task.target_name) return vmLabel({ number: task.target_number, name: task.target_name });
	return task.target_id && !/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(task.target_id) ? task.target_id : '–';
}

/** "QEMU emulator version 10.0.13 (Debian 1:10.0.13+ds…)" → "QEMU 10.0.13". */
export function formatQemu(raw: string): string {
	const v = raw.match(/\d+\.\d+(?:\.\d+)?/)?.[0];
	return v ? `QEMU ${v}` : raw;
}

/** Porcentaje 0..100 acotado; 0 si no es un número. */
export function clampPct(p: number): number {
	return Number.isFinite(p) ? Math.min(100, Math.max(0, p)) : 0;
}

/** IP de una VM para mostrar, con su origen; en red puente puede no conocerse todavía. */
export function formatIp(vm: { ip?: string | null; ip_source?: 'assigned' | 'static' | 'observed' | null }): string {
	if (!vm.ip) return t('ip.waiting');
	if (vm.ip_source === 'static') return `${vm.ip} (${t('ip.static')})`;
	if (vm.ip_source === 'observed') return `${vm.ip} (${t('ip.observed')})`;
	return vm.ip;
}

/** Segundos → "3 d 4 h", "2 h 5 min", "7 min" (lo justo para saber cuánto lleva encendida). */
export function formatUptime(secs: number): string {
	const s = Math.max(0, Math.floor(secs));
	const [d, h, m] = [Math.floor(s / 86400), Math.floor((s % 86400) / 3600), Math.floor((s % 3600) / 60)];
	if (d) return `${d} d ${h} h`;
	if (h) return `${h} h ${m} min`;
	return `${m} min`;
}

/** Etiquetas: "Prod, db  web" → ["prod", "db", "web"], sin repetidas. */
export function parseTags(raw: string): string[] {
	return [...new Set(raw.toLowerCase().split(/[\s,]+/).filter(Boolean))];
}

/** Texto de `prefijo.id` en el diccionario, o el id tal cual si no está. */
function lookup(prefix: string, id: string): string {
	const k = `${prefix}.${id}`;
	return k in dicts.es ? t(k as Key) : id;
}

/** 850 → "0,9 s", 75000 → "1 min 15 s". */
export function formatMs(ms: number | null | undefined): string {
	if (ms == null) return '–';
	const s = Math.round(ms / 1000);
	if (ms < 10_000) return `${(ms / 1000).toLocaleString(i18n.lang, { maximumFractionDigits: 1 })} s`;
	if (s < 60) return `${s} s`;
	return s < 3600 ? `${Math.floor(s / 60)} min ${s % 60} s` : formatUptime(s);
}

/** Acciones que puede tener el historial de una VM. */
export const ACTIONS = Object.keys(dicts.es).filter((k) => k.startsWith('action.')).map((k) => k.slice(7));

/** Nombre legible de una acción del historial. */
export const actionLabel = (action: string) => lookup('action', action);

export const taskLabel = (kind: string) => lookup('taskKind', kind);

/** Tipos de tarea que conoce la web. */
export const TASK_KINDS = Object.keys(dicts.es).filter((k) => k.startsWith('taskKind.')).map((k) => k.slice(9));

/** Nombre del estado de una tarea. */
export const taskStatus = (status: string) => lookup('taskStatus', status);

/** Modelos de CPU que acepta el servidor; `host` es la CPU del nodo tal cual. */
export const CPU_MODELS = ['host', 'qemu64', 'Nehalem', 'Haswell-noTSX', 'EPYC'];

/** Nombre del modelo de tarjeta de red, como en los formularios. */
export const NIC_MODELS: Record<NicModel, string> = {
	virtio: 'virtio',
	e1000: 'Intel e1000',
	e1000e: 'Intel e1000e',
	vmxnet3: 'VMware vmxnet3'
};
