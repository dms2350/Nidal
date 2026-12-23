import { describe, expect, it } from 'vitest';
import { buildRequest, suggestExtraIso, validateForm, type CreateForm } from './create';

const base: CreateForm = {
	source: 'cloud',
	image: 'debian-13',
	name: ' web ',
	vcpus: 2,
	memoryMb: 1024,
	diskGb: null,
	firmware: 'bios',
	sshKeys: '  ssh-ed25519 AAAA a@b  \n\n ssh-rsa BBBB c@d\n',
	extraIso: 'virtio-win.iso',
	network: '',
	ip: '',
	gateway: '',
	diskBus: 'virtio',
	nicModel: 'virtio',
	node: '',
	store: '',
	cpu: 'host',
	tpm: false,
	secureBoot: false,
	guestAgent: true
};

describe('buildRequest', () => {
	it('cloud: recorta y quita las claves vacías y no manda extra_iso', () => {
		const r = buildRequest(base);
		expect(r.ssh_keys).toEqual(['ssh-ed25519 AAAA a@b', 'ssh-rsa BBBB c@d']);
		expect(r).not.toHaveProperty('extra_iso');
		expect(r.guest_agent).toBe(true);
		expect(buildRequest({ ...base, guestAgent: false }).guest_agent).toBe(false);
		expect(r).toMatchObject({ name: 'web', image: 'debian-13', vcpus: 2, memory_mb: 1024, disk_gb: null, network: null });
		expect(buildRequest({ ...base, network: 'lan' }).network).toBe('lan');
		expect(r.node).toBeNull();
		expect(buildRequest({ ...base, node: 'n2' }).node).toBe('n2');
		expect(buildRequest(base).store).toBeNull();
		expect(buildRequest({ ...base, store: 'nas' }).store).toBe('nas');
		expect(buildRequest({ ...base, cpu: 'EPYC' }).cpu).toBe('EPYC');
		expect(buildRequest({ ...base, tpm: true }).tpm).toBe(true);
		expect(buildRequest({ ...base, secureBoot: true }).secure_boot).toBe(false);
		expect(buildRequest({ ...base, secureBoot: true, firmware: 'uefi' }).secure_boot).toBe(true);
		expect(buildRequest({ ...base, network: 'lan', ip: ' 192.168.1.50/24 ', gateway: '192.168.1.1' })).toMatchObject({
			ip: '192.168.1.50/24',
			gateway: '192.168.1.1'
		});
		expect(r).toMatchObject({ ip: null, gateway: null });
	});
	it('ISO: no manda claves, sugiere 20 GiB y lleva el segundo CD', () => {
		const r = buildRequest({ ...base, source: 'iso', image: 'alpine.iso' });
		expect(r).not.toHaveProperty('ssh_keys');
		expect(r.disk_gb).toBe(20);
		expect(r.extra_iso).toBe('virtio-win.iso');
		expect(buildRequest({ ...base, source: 'iso', diskGb: 40, extraIso: '', name: '' })).toMatchObject({
			disk_gb: 40,
			extra_iso: null,
			name: null
		});
	});
});

describe('validateForm', () => {
	const fields = (f: CreateForm, cpus = 8) => validateForm(f, cpus).map((e) => e.field);
	it('acepta un formulario correcto', () => {
		expect(fields(base)).toEqual([]);
	});
	it('IP fija: con prefijo y siempre con puerta de enlace', () => {
		expect(fields({ ...base, ip: '192.168.1.50/24', gateway: '192.168.1.1' })).toEqual([]);
		expect(fields({ ...base, ip: '192.168.1.50', gateway: '192.168.1.1' })).toEqual(['ip']);
		expect(fields({ ...base, ip: '192.168.1.300/24', gateway: '192.168.1.1' })).toEqual(['ip']);
		expect(fields({ ...base, ip: '192.168.1.50/24' })).toEqual(['gateway']);
		expect(fields({ ...base, gateway: '192.168.1.1' })).toEqual(['ip']);
	});
	it('rechaza lo que rechazaría el servidor', () => {
		expect(fields({ ...base, name: 'Web_1' })).toEqual(['name']);
		expect(fields({ ...base, vcpus: 0 })).toEqual(['vcpus']);
		expect(fields({ ...base, vcpus: 9 })).toEqual(['vcpus']);
		expect(fields({ ...base, memoryMb: 128 })).toEqual(['memory_mb']);
		expect(fields({ ...base, diskGb: 5000 })).toEqual(['disk_gb']);
		expect(fields({ ...base, image: '' })).toEqual(['image']);
	});
	it('claves opcionales (disco importado) pero válidas; sin claves no hay IP fija', () => {
		expect(fields({ ...base, sshKeys: '\n ' })).toEqual([]);
		expect(fields({ ...base, sshKeys: '', ip: '192.168.1.50/24', gateway: '192.168.1.1' })).toEqual(['ip']);
		expect(fields({ ...base, sshKeys: 'password123' })).toEqual(['ssh_keys']);
		expect(fields({ ...base, source: 'iso', sshKeys: '' })).toEqual([]);
	});
});

describe('suggestExtraIso', () => {
	it('elige la primera ISO de virtio-win', () => {
		const imgs = [
			{ name: 'alpine.iso', format: 'iso' },
			{ name: 'virtio-win-0.1.iso', format: 'iso' },
			{ name: 'virtio-win-qcow', format: 'qcow2' }
		];
		expect(suggestExtraIso(imgs)).toBe('virtio-win-0.1.iso');
		expect(suggestExtraIso(imgs.slice(0, 1))).toBe('');
	});
});
