import type { NicModel } from '#lib/api/client.ts';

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
	return `${i === 0 ? Math.round(v) : v.toFixed(v < 10 ? 1 : 0)} ${UNITS[i]}`.replace('.', ',');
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
	if (!vm.ip) return 'esperando tráfico de la VM';
	if (vm.ip_source === 'static') return `${vm.ip} (fija)`;
	if (vm.ip_source === 'observed') return `${vm.ip} (DHCP del router)`;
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

const ACTIONS: Record<string, string> = {
	create: 'Creada',
	start: 'Encender',
	stop: 'Apagar',
	force_stop: 'Forzar apagado',
	pause: 'Pausar',
	resume: 'Reanudar',
	resources: 'Cambiar recursos',
	settings: 'Cambiar notas o arranque',
	cdrom: 'Cambiar CD',
	autostart: 'Inicio automático',
	guest_shutdown: 'Apagada desde dentro',
	snapshot: 'Crear instantánea',
	snapshot_revert: 'Volver a una instantánea',
	snapshot_delete: 'Borrar instantánea',
	backup: 'Copia de seguridad',
	restore: 'Restaurar una copia',
	firewall: 'Cambiar el cortafuegos',
	nic_add: 'Añadir tarjeta de red',
	nic_remove: 'Quitar tarjeta de red',
	disk_add: 'Añadir disco',
	disk_remove: 'Quitar disco'
};

/** Nombre legible de una acción del historial. */
export function actionLabel(action: string): string {
	return ACTIONS[action] ?? action;
}

const TASK_KINDS: Record<string, string> = {
	iso_download: 'Descarga de ISO',
	disk_clone: 'Guardar disco',
	disk_import: 'Importar disco',
	backup: 'Copia de seguridad',
	backup_job: 'Copias programadas',
	restore: 'Restaurar copia',
	backup_to_image: 'Copia a imagen'
};

export function taskLabel(kind: string): string {
	return TASK_KINDS[kind] ?? kind;
}

/** Nombre del estado de una tarea. */
export const TASK_STATUS: Record<string, string> = { queued: 'En cola', running: 'En curso', succeeded: 'Completada', failed: 'Fallida' };

/** Nombre del modelo de tarjeta de red, como en los formularios. */
export const NIC_MODELS: Record<NicModel, string> = {
	virtio: 'virtio',
	e1000: 'Intel e1000',
	e1000e: 'Intel e1000e',
	vmxnet3: 'VMware vmxnet3'
};
