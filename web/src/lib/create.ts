import type { CreateInstanceRequest, FieldError, ImageView, NicModel } from '#lib/api/client.ts';
import { isSharedStore, parseTags, toGb, toMb } from '#lib/format.ts';
import { t } from '#lib/i18n/index.svelte.ts';

/** Sistema que se va a instalar desde una ISO: ajusta el resto del hardware. */
export type Os = 'linux' | 'windows11' | 'windows' | 'other';

export interface CreateForm {
	os: Os;
	/** Texto libre, como en la ficha: separadas por comas o espacios. */
	tags: string;
	autostart: boolean;
	startOrder: number;
	/** Segundos que tiene su sistema para apagarse. */
	stopTimeout: number;
	/** Solo cuenta con los discos en un almacén compartido. */
	ha: boolean;
	/** Encenderla al terminar de crearla. */
	start: boolean;
	/** Tamaños en GB de los discos de datos. */
	dataDisks: (number | null)[];
	extraNics: { network: string; model: NicModel }[];
	source: 'cloud' | 'iso';
	image: string;
	name: string;
	/** Número de la VM; vacío, el siguiente. */
	number: number | null;
	/** Con el que se entra por SSH a una imagen cloud; vacío, `nidal`. */
	user: string;
	vcpus: number;
	/** En GB; la API la quiere en MiB. */
	memoryGb: number;
	diskGb: number | null;
	firmware: 'bios' | 'uefi';
	sshKeys: string;
	extraIso: string;
	network: string;
	/** IP fija con prefijo y puerta de enlace (solo red puente); vacías = DHCP del router. */
	ip: string;
	gateway: string;
	/** SATA y e1000: para discos importados sin drivers virtio (Windows de VMware). */
	diskBus: 'virtio' | 'sata';
	nicModel: NicModel;
	/** Id del nodo; vacío = lo elige el servidor (el de más memoria libre con la imagen). */
	node: string;
	/** Almacén NFS o pool de volúmenes finos de los discos; vacío = el disco local del nodo. */
	store: string;
	/** Modelo de CPU (`host` = la del nodo). */
	cpu: string;
	/** TPM 2.0 virtual. */
	tpm: boolean;
	/** Secure Boot; solo cuenta con UEFI. */
	secureBoot: boolean;
	/** cloud-init instala qemu-guest-agent (solo imágenes cloud con claves). */
	guestAgent: boolean;
}

export const DEFAULT_ISO_DISK_GB = 20;
export const DEFAULT_STOP_TIMEOUT = 30;
/** Los topes del servidor. */
export const MAX_DATA_DISKS = 3;
export const MAX_EXTRA_NICS = 7;

/**
 * Hardware con el que cada sistema se instala sin tocar nada. Windows no trae los drivers de virtio: usa
 * SATA y e1000, y lleva la ISO de drivers, si la hay, en el segundo CD para ponerlos después.
 */
export function osDefaults(os: Os, images: Pick<ImageView, 'name' | 'format'>[]): Partial<CreateForm> {
	const windows = os === 'windows' || os === 'windows11';
	const base: Partial<CreateForm> = {
		firmware: 'bios',
		secureBoot: false,
		tpm: false,
		diskBus: windows ? 'sata' : 'virtio',
		nicModel: windows ? 'e1000' : 'virtio',
		extraIso: windows ? suggestExtraIso(images) : '',
		vcpus: windows ? 2 : 1,
		memoryGb: windows ? 4 : 1,
		diskGb: windows ? 64 : DEFAULT_ISO_DISK_GB,
		// Un Windows 11 recién instalado tarda unos 40 s; con actualizaciones por poner, mucho más.
		stopTimeout: windows ? 180 : DEFAULT_STOP_TIMEOUT
	};
	if (os === 'windows11') return { ...base, firmware: 'uefi', secureBoot: true, tpm: true };
	// Otros sistemas (BSD, uno antiguo…): lo que más compatible es.
	if (os === 'other') return { ...base, diskBus: 'sata', nicModel: 'e1000' };
	return base;
}

/** El sistema que sugiere el nombre de la ISO; sin pistas, Linux. */
export function guessOs(iso: string): Os {
	if (/win(dows)?[-_. ]?11|server[-_. ]?2025/i.test(iso)) return 'windows11';
	if (/^win|windows|server[-_. ]?20\d\d/i.test(iso) && !/^virtio-win/i.test(iso)) return 'windows';
	if (/bsd|opnsense|pfsense|solaris|omnios/i.test(iso)) return 'other';
	return 'linux';
}

/** Petición a partir del formulario: con ISO no hay claves; con cloud se recortan y se quitan las vacías. */
export function buildRequest(f: CreateForm): CreateInstanceRequest {
	const iso = f.source === 'iso';
	return {
		image: f.image,
		name: f.name.trim() || null,
		number: f.number,
		vcpus: f.vcpus,
		memory_mb: toMb(f.memoryGb),
		disk_gb: f.diskGb ?? (iso ? DEFAULT_ISO_DISK_GB : null),
		firmware: f.firmware,
		network: f.network || null,
		ip: f.ip.trim() || null,
		gateway: f.gateway.trim() || null,
		disk_bus: f.diskBus,
		nic_model: f.nicModel,
		node: f.node || null,
		store: f.store || null,
		cpu: f.cpu,
		tpm: f.tpm,
		rtc_local: f.os.startsWith('windows'),
		secure_boot: f.secureBoot && f.firmware === 'uefi',
		tags: parseTags(f.tags),
		autostart: f.autostart,
		start_order: f.startOrder,
		shutdown_timeout: f.stopTimeout,
		ha: f.ha && !!f.store && isSharedStore(f.store),
		start: f.start,
		data_disks: f.dataDisks.map((size_gb) => ({ size_gb: size_gb ?? 0 })),
		extra_nics: f.extraNics,
		...(iso
			? { extra_iso: f.extraIso || null }
			: {
					user: f.user.trim() || null,
					guest_agent: f.guestAgent,
					ssh_keys: f.sshKeys
						.split('\n')
						.map((k) => k.trim())
						.filter(Boolean)
				})
	};
}

const HOSTNAME = /^[a-z]([a-z0-9-]{0,61}[a-z0-9])?$/;
const IPV4 = /^((25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(25[0-5]|2[0-4]\d|1?\d?\d)$/;

export const SIZES = ['small', 'medium', 'large'] as const;
export type Size = (typeof SIZES)[number];
/** vCPU, RAM y disco, en GB, de cada tamaño. */
const LINUX: Record<Size, Resources> = { small: [1, 1, 10], medium: [2, 4, 20], large: [4, 8, 40] };
const WINDOWS: Record<Size, Resources> = { small: [2, 4, 64], medium: [4, 8, 100], large: [6, 16, 200] };
type Resources = [vcpus: number, memoryGb: number, diskGb: number];

/** Lo que hay donde va a ir la VM; lo que no se sabe, sin poner. */
export interface Room {
	cpus?: number;
	/** MiB que se pueden dar a una VM para encenderla. */
	memoryMb?: number;
	/** Bytes libres del almacén de sus discos. */
	disk?: number;
}

const fits = ([vcpus, gb, disk]: Resources, room: Room) =>
	vcpus <= (room.cpus || Infinity) && toMb(gb) <= (room.memoryMb ?? Infinity) && disk * 1024 ** 3 <= (room.disk ?? Infinity);

/** Los tamaños que caben para ese sistema. El disco no baja de `minDisk`, el de la imagen. */
export function sizesFor(os: Os, room: Room, minDisk = 0): [Size, Resources][] {
	const all = os.startsWith('windows') ? WINDOWS : LINUX;
	return SIZES.map((s): [Size, Resources] => [s, [all[s][0], all[s][1], Math.max(all[s][2], minDisk)]]).filter(([, x]) => fits(x, room));
}

/** El que se propone: el mediano si se lleva como mucho la cuarta parte de la RAM libre; si no, el pequeño. */
export function suggestSize(os: Os, room: Room, minDisk = 0): Resources | undefined {
	const sizes = Object.fromEntries(sizesFor(os, room, minDisk)) as Partial<Record<Size, Resources>>;
	const { small, medium } = sizes;
	return medium && toMb(medium[1]) * 4 <= (room.memoryMb ?? 0) ? medium : small;
}

/** Lo que pide de más el formulario. El servidor lo deja crear: solo se avisa. */
export function excess(f: CreateForm, room: Room): ('vcpus' | 'memory' | 'disk')[] {
	const disk = [f.diskGb ?? 0, ...f.dataDisks.map((d) => d ?? 0)].reduce((a, b) => a + b, 0);
	return [
		f.vcpus > (room.cpus || Infinity) && ('vcpus' as const),
		toMb(f.memoryGb) > (room.memoryMb ?? Infinity) && ('memory' as const),
		disk * 1024 ** 3 > (room.disk ?? Infinity) && ('disk' as const)
	].filter((x) => x !== false);
}

/** Los topes del servidor. */
export const MAX_VCPUS = 64;
export const [MIN_RAM_MB, MAX_RAM_MB] = [256, 262144];

/** El usuario de una imagen cloud si no se elige otro. */
export const DEFAULT_USER = 'nidal';

/** Las mismas reglas que valida el servidor, para avisar antes de enviar. */
export function validateForm(f: CreateForm): FieldError[] {
	const errs: FieldError[] = [];
	const bad = (field: string, message: string) => errs.push({ field, message });
	if (!f.image) bad('image', t('val.image'));
	if (f.name.trim() && !HOSTNAME.test(f.name.trim()))
		bad('name', t('val.name'));
	if (f.number !== null && !(Number.isInteger(f.number) && f.number >= 100 && f.number <= 999_999_999)) bad('number', t('val.number'));
	if (!Number.isInteger(f.vcpus) || f.vcpus < 1 || f.vcpus > MAX_VCPUS) bad('vcpus', t('val.vcpus', { max: MAX_VCPUS }));
	const mb = toMb(f.memoryGb);
	if (!(mb >= MIN_RAM_MB && mb <= MAX_RAM_MB)) bad('memory_mb', t('val.memory'));
	if (f.diskGb !== null && (!Number.isInteger(f.diskGb) || f.diskGb < 1 || f.diskGb > 2048))
		bad('disk_gb', t('val.disk'));
	if (f.dataDisks.some((d) => d === null || !Number.isInteger(d) || d < 1 || d > 2048)) bad('data_disks', t('val.disk'));
	if (!parseTags(f.tags).every((x) => /^[a-z0-9][a-z0-9-]{0,31}$/.test(x))) bad('tags', t('val.tags'));
	if (!Number.isInteger(f.startOrder) || f.startOrder < 0 || f.startOrder > 9999) bad('start_order', t('val.startOrder'));
	if (!Number.isInteger(f.stopTimeout) || f.stopTimeout < 10 || f.stopTimeout > 300) bad('shutdown_timeout', t('val.stopTimeout'));
	const [ip, gw] = [f.ip.trim(), f.gateway.trim()];
	if (ip && !(/^[^/]+\/([89]|[12]\d|30)$/.test(ip) && IPV4.test(ip.split('/')[0])))
		bad('ip', t('val.ip'));
	if (gw && !IPV4.test(gw)) bad('gateway', t('val.gateway'));
	else if (ip && !gw) bad('gateway', t('val.gatewayNeeded'));
	else if (gw && !ip) bad('ip', t('val.ipMissing'));
	if (f.source === 'cloud') {
		const keys = f.sshKeys.split('\n').map((k) => k.trim()).filter(Boolean);
		// Sin claves no hay cloud-init (discos importados): la IP fija no se aplicaría.
		if (keys.length === 0 && ip) bad('ip', t('val.ipNoKeys'));
		else if (keys.length && !keys.every((k) => /^(ssh-ed25519|ssh-rsa|ecdsa-sha2-|sk-)/.test(k)))
			bad('ssh_keys', t('val.keys'));
	}
	return errs;
}

/** La primera ISO de virtio-win, para sugerirla como segundo CD. */
export function suggestExtraIso(images: Pick<ImageView, 'name' | 'format'>[]): string {
	return images.find((i) => i.format === 'iso' && /^virtio-win/i.test(i.name))?.name ?? '';
}
