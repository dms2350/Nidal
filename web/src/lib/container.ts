import type { ContainerConfig, CreateContainerRequest, FieldError, ImageView } from '#lib/api/client.ts';
import { parseTags, toGb, toMb } from '#lib/format.ts';
import { t } from '#lib/i18n/index.svelte.ts';
import type { Room } from '#lib/create.ts';

/** Lo del contenedor como se escribe en un formulario: la API lo quiere en MiB y con nulos. */
export interface ConfigForm {
	swapGb: number;
	nesting: boolean;
	ip6: 'auto' | 'none' | 'static';
	ip6Address: string;
	gateway6: string;
	/** Separados por comas o espacios. */
	dns: string;
	search: string;
}

export interface ContainerForm {
	template: string;
	name: string;
	number: number | null;
	password: string;
	password2: string;
	sshKeys: string;
	vcpus: number;
	memoryGb: number;
	diskGb: number;
	network: string;
	ip: string;
	gateway: string;
	node: string;
	store: string;
	tags: string;
	autostart: boolean;
	start: boolean;
	config: ConfigForm;
}

export function configForm(c: ContainerConfig): ConfigForm {
	const fixed = !!c.ip6 && c.ip6 !== 'none';
	return {
		swapGb: toGb(c.swap_mb ?? 0),
		nesting: c.nesting ?? true,
		ip6: fixed ? 'static' : c.ip6 === 'none' ? 'none' : 'auto',
		ip6Address: fixed ? c.ip6! : '',
		gateway6: c.gateway6 ?? '',
		dns: (c.dns ?? []).join(', '),
		search: c.search ?? ''
	};
}

export function buildConfig(f: ConfigForm): ContainerConfig {
	const fixed = f.ip6 === 'static';
	return {
		swap_mb: toMb(f.swapGb),
		nesting: f.nesting,
		ip6: fixed ? f.ip6Address.trim() : f.ip6 === 'none' ? 'none' : null,
		gateway6: (fixed && f.gateway6.trim()) || null,
		dns: f.dns.split(/[\s,]+/).filter(Boolean),
		search: f.search.trim() || null
	};
}

export const newContainer = (): ContainerForm => ({
	template: '',
	name: '',
	number: null,
	password: '',
	password2: '',
	sshKeys: '',
	vcpus: 1,
	memoryGb: 0.5,
	diskGb: 8,
	network: 'default',
	ip: '',
	gateway: '',
	node: '',
	store: '',
	tags: '',
	autostart: true,
	start: true,
	config: configForm({ swap_mb: 512, nesting: true, ip6: null, gateway6: null, dns: [], search: null })
});

const keys = (f: ContainerForm) =>
	f.sshKeys
		.split('\n')
		.map((k) => k.trim())
		.filter(Boolean);

export function buildContainer(f: ContainerForm): CreateContainerRequest {
	return {
		template: f.template,
		name: f.name.trim() || null,
		number: f.number,
		password: f.password || null,
		ssh_keys: keys(f),
		vcpus: f.vcpus,
		memory_mb: toMb(f.memoryGb),
		disk_gb: f.diskGb,
		network: f.network || null,
		ip: f.ip.trim() || null,
		gateway: f.gateway.trim() || null,
		node: f.node || null,
		store: f.store || null,
		tags: parseTags(f.tags),
		autostart: f.autostart,
		start: f.start,
		config: buildConfig(f.config)
	};
}

export const templates = (images: ImageView[]) => images.filter((i) => i.format === 'container');

/** Lo que se ve antes de enviar; lo demás lo dice el servidor en su campo. */
export function validateContainer(f: ContainerForm): FieldError[] {
	const errs: FieldError[] = [];
	const bad = (field: string, message: string) => errs.push({ field, message });
	if (!f.template) bad('template', t('ct.needTemplate'));
	if (f.name.trim() && !/^[a-z]([a-z0-9-]{0,61}[a-z0-9])?$/.test(f.name.trim())) bad('name', t('val.name'));
	if (!Number.isInteger(f.vcpus) || f.vcpus < 1 || f.vcpus > 64) bad('vcpus', t('val.vcpus', { max: 64 }));
	const mb = toMb(f.memoryGb);
	if (!(mb >= 64 && mb <= 262144)) bad('memory_mb', t('ct.memoryRange'));
	if (!Number.isInteger(f.diskGb) || f.diskGb < 1 || f.diskGb > 2048) bad('disk_gb', t('val.disk'));
	if (!(f.config.swapGb >= 0 && f.config.swapGb <= 256)) bad('swap_mb', t('ct.swapRange'));
	if (f.password && [...f.password].length < 5) bad('password', t('ct.passwordShort'));
	else if (!f.password && !keys(f).length) bad('password', t('ct.needAccess'));
	else if (f.password !== f.password2) bad('password2', t('ct.passwordDiffers'));
	return errs;
}

/** Lo que pide de más: el servidor lo deja crear, solo se avisa. */
export function containerExcess(f: ContainerForm, room: Room): ('vcpus' | 'memory' | 'disk')[] {
	return [
		f.vcpus > (room.cpus || Infinity) && ('vcpus' as const),
		toMb(f.memoryGb) > (room.memoryMb ?? Infinity) && ('memory' as const),
		f.diskGb * 1024 ** 3 > (room.disk ?? Infinity) && ('disk' as const)
	].filter((x) => x !== false);
}
