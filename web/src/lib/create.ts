import type { CreateInstanceRequest, FieldError, ImageView, NicModel } from '#lib/api/client.ts';

export interface CreateForm {
	source: 'cloud' | 'iso';
	image: string;
	name: string;
	vcpus: number;
	memoryMb: number;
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
}

export const DEFAULT_ISO_DISK_GB = 20;

/** Petición a partir del formulario: con ISO no hay claves; con cloud se recortan y se quitan las vacías. */
export function buildRequest(f: CreateForm): CreateInstanceRequest {
	const iso = f.source === 'iso';
	return {
		image: f.image,
		name: f.name.trim() || null,
		vcpus: f.vcpus,
		memory_mb: f.memoryMb,
		disk_gb: f.diskGb ?? (iso ? DEFAULT_ISO_DISK_GB : null),
		firmware: f.firmware,
		network: f.network || null,
		ip: f.ip.trim() || null,
		gateway: f.gateway.trim() || null,
		disk_bus: f.diskBus,
		nic_model: f.nicModel,
		node: f.node || null,
		...(iso
			? { extra_iso: f.extraIso || null }
			: {
					ssh_keys: f.sshKeys
						.split('\n')
						.map((k) => k.trim())
						.filter(Boolean)
				})
	};
}

const HOSTNAME = /^[a-z]([a-z0-9-]{0,61}[a-z0-9])?$/;
const IPV4 = /^((25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(25[0-5]|2[0-4]\d|1?\d?\d)$/;

/** Las mismas reglas que valida el servidor, para avisar antes de enviar. */
export function validateForm(f: CreateForm, hostCpus: number): FieldError[] {
	const errs: FieldError[] = [];
	const bad = (field: string, message: string) => errs.push({ field, message });
	if (!f.image) bad('image', 'elige una imagen');
	if (f.name.trim() && !HOSTNAME.test(f.name.trim()))
		bad('name', 'minúsculas, números y guiones; empieza por letra');
	if (!Number.isInteger(f.vcpus) || f.vcpus < 1 || f.vcpus > Math.max(hostCpus, 1))
		bad('vcpus', `entre 1 y ${Math.max(hostCpus, 1)}`);
	if (!Number.isInteger(f.memoryMb) || f.memoryMb < 256) bad('memory_mb', 'al menos 256 MiB');
	if (f.diskGb !== null && (!Number.isInteger(f.diskGb) || f.diskGb < 1 || f.diskGb > 2048))
		bad('disk_gb', 'entre 1 y 2048 GiB');
	const [ip, gw] = [f.ip.trim(), f.gateway.trim()];
	if (ip && !(/^[^/]+\/([89]|[12]\d|30)$/.test(ip) && IPV4.test(ip.split('/')[0])))
		bad('ip', 'IP con prefijo, p. ej. 192.168.1.50/24');
	if (gw && !IPV4.test(gw)) bad('gateway', 'p. ej. 192.168.1.1');
	else if (ip && !gw) bad('gateway', 'con una IP fija hace falta la puerta de enlace');
	else if (gw && !ip) bad('ip', 'falta la IP fija');
	if (f.source === 'cloud') {
		const keys = f.sshKeys.split('\n').map((k) => k.trim()).filter(Boolean);
		// Sin claves no hay cloud-init (discos importados): la IP fija no se aplicaría.
		if (keys.length === 0 && ip) bad('ip', 'sin claves SSH no hay cloud-init que aplique la IP fija');
		else if (keys.length && !keys.every((k) => /^(ssh-ed25519|ssh-rsa|ecdsa-sha2-|sk-)/.test(k)))
			bad('ssh_keys', 'una clave por línea, empezando por ssh-ed25519, ssh-rsa, ecdsa-sha2- o sk-');
	}
	return errs;
}

/** La primera ISO de virtio-win, para sugerirla como segundo CD. */
export function suggestExtraIso(images: Pick<ImageView, 'name' | 'format'>[]): string {
	return images.find((i) => i.format === 'iso' && /^virtio-win/i.test(i.name))?.name ?? '';
}
