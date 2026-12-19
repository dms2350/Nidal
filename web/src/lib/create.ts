import type { CreateInstanceRequest, FieldError, ImageView } from '#lib/api/client.ts';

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
	if (f.source === 'cloud') {
		const keys = f.sshKeys.split('\n').map((k) => k.trim()).filter(Boolean);
		if (keys.length === 0) bad('ssh_keys', 'una imagen cloud necesita al menos una clave SSH');
		else if (!keys.every((k) => /^(ssh-ed25519|ssh-rsa|ecdsa-sha2-|sk-)/.test(k)))
			bad('ssh_keys', 'una clave por línea, empezando por ssh-ed25519, ssh-rsa, ecdsa-sha2- o sk-');
	}
	return errs;
}

/** La primera ISO de virtio-win, para sugerirla como segundo CD. */
export function suggestExtraIso(images: Pick<ImageView, 'name' | 'format'>[]): string {
	return images.find((i) => i.format === 'iso' && /^virtio-win/i.test(i.name))?.name ?? '';
}
